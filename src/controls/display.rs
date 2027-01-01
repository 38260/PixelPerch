//! Screen brightness: the built-in panel through WMI, external monitors
//! through DDC/CI. Both are best-effort; a PC with neither gets Unsupported.

use std::cell::Cell;
use std::collections::{BTreeMap, HashSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::Devices::Display::{
    DestroyPhysicalMonitors, GetMonitorBrightness, GetNumberOfPhysicalMonitorsFromHMONITOR, GetPhysicalMonitorsFromHMONITOR,
    GetVCPFeatureAndVCPFeatureReply, PHYSICAL_MONITOR, SetMonitorBrightness, SetVCPFeature,
};
use windows::Win32::Foundation::{LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    DISPLAY_DEVICEW, EnumDisplayDevicesW, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, CoCreateInstance, CoSetProxyBlanket, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
use windows::Win32::System::Variant::{VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_I4};
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, IWbemServices, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_INFINITE,
    WbemLocator,
};
use windows::core::{BOOL, BSTR, PCWSTR, Result, w};

/// A screen whose brightness can change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    /// The laptop's own panel, through WMI.
    BuiltIn,
    /// An external monitor that answers DDC/CI: the 1st, 2nd, ... one.
    External(usize),
}

/// 屏幕序号只在同一服务、同一次枚举中有效。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScreenListId {
    service: u64,
    revision: u64,
}

impl ScreenListId {
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self { service: NEXT.fetch_add(1, Ordering::Relaxed), revision: 0 }
    }

    pub fn same_service(self, other: Self) -> bool {
        self.service == other.service
    }

    pub(super) fn next_revision(self) -> Self {
        Self { revision: self.revision + 1, ..self }
    }

    pub fn target(self, screen: Screen) -> BrightnessTarget {
        BrightnessTarget { list: self, screen }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BrightnessTarget {
    pub list: ScreenListId,
    pub screen: Screen,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScreenBrightness {
    pub screen: Screen,
    pub brightness: Option<f32>,
}

/// The screens in the order the brightness card lists them: the
/// built-in panel first.
pub fn screens(built_in: bool, externals: usize) -> Vec<Screen> {
    built_in.then_some(Screen::BuiltIn).into_iter().chain((0..externals).map(Screen::External)).collect()
}

pub struct Display {
    list: ScreenListId,
    wmi: Option<IWbemServices>,
    built_in: bool,
    /// External monitors that answered DDC/CI when last looked for.
    ddc: Vec<Ddc>,
    /// The screen last adjusted, used as the recovery target after a miss.
    chosen: Option<Screen>,
    /// The physical identity of `chosen` when it is an external monitor, so
    /// rediscovery keeps the same target even if another monitor drops out or
    /// shares an HMONITOR with a sibling.
    chosen_key: Option<DdcTarget>,
    /// The monitors there were when last looked for (handles and device IDs).
    monitors: Vec<MonitorKey>,
    /// 最近确认支持亮度控制的物理屏幕，短暂漏读后仍可定向恢复。
    known: Vec<DdcTarget>,
    /// When the chosen screen last failed to answer and was looked for again.
    looked: Option<std::time::Instant>,
    recovery_attempts: u32,
}

impl Display {
    pub fn new(list: ScreenListId) -> Display {
        let wmi = connect().ok();
        let mut d = Display {
            list,
            wmi,
            built_in: false,
            ddc: Vec::new(),
            chosen: None,
            chosen_key: None,
            monitors: Vec::new(),
            known: Vec::new(),
            looked: None,
            recovery_attempts: 0,
        };
        d.find_screens();
        d
    }

    pub fn list_id(&self) -> ScreenListId {
        self.list
    }

    /// Looks again for the screens whose brightness can change. It talks to
    /// each external monitor, which is slow: only at the start, when a
    /// monitor comes or goes, and when a previously working screen stops
    /// answering.
    fn find_screens(&mut self) {
        self.built_in = self.wmi.as_ref().is_some_and(|s| wmi_brightness(s).is_ok());
        let list = connected_monitors();
        let ddc = ddc_screens(&list);
        self.monitors = list.into_iter().map(|(_, k)| k).collect();
        self.replace_external_screens(ddc);
    }

    fn replace_external_screens(&mut self, ddc: Vec<Ddc>) {
        self.list = self.list.next_revision();
        self.known.retain(|target| self.monitors.contains(&target.key));
        for monitor in &ddc {
            if !self.known.contains(&monitor.target) {
                self.known.push(monitor.target.clone());
            }
        }
        self.ddc = ddc;
        let all = self.screens();
        if let Some(target) = &self.chosen_key {
            if let Some(i) = self.ddc.iter().position(|m| &m.target == target) {
                self.chosen = Some(Screen::External(i));
            } else {
                self.chosen = all.first().copied();
                self.chosen_key = self.chosen_external_key();
            }
        } else if self.chosen.is_none_or(|c| !all.contains(&c)) {
            self.chosen = all.first().copied();
            self.chosen_key = self.chosen_external_key();
        }
    }

    fn chosen_external_key(&self) -> Option<DdcTarget> {
        match self.chosen? {
            Screen::BuiltIn => None,
            Screen::External(i) => self.ddc.get(i).map(|m| m.target.clone()),
        }
    }

    /// A monitor was plugged in, out or swapped: look again. True means the
    /// screen list was rebuilt, so old positional levels must not be reused.
    fn follow_monitors(&mut self) -> bool {
        let now: Vec<MonitorKey> = connected_monitors().into_iter().map(|(_, k)| k).collect();
        if now != self.monitors {
            self.recovery_attempts = 0;
            self.looked = None;
            self.find_screens();
            true
        } else {
            false
        }
    }

    /// Re-probes after a missed reply, at most every half minute. Handles can
    /// go stale over sleep, so the monitor has to be found again.
    fn retry_screens(&mut self, missing: bool) -> bool {
        self.retry_screens_at(missing, std::time::Instant::now(), Self::find_screens)
    }

    fn retry_screens_at(&mut self, missing: bool, now: std::time::Instant, refresh: impl FnOnce(&mut Self)) -> bool {
        if self.recovery_attempts >= MAX_RECOVERY_ATTEMPTS || !should_look_again(missing, self.looked, now) {
            return false;
        }
        self.looked = Some(now);
        self.recovery_attempts += 1;
        refresh(self);
        true
    }

    fn missing_screens(&self, levels: &[ScreenBrightness]) -> bool {
        levels.iter().any(|entry| entry.brightness.is_none())
            || self.known.iter().any(|target| !self.ddc.iter().any(|monitor| monitor.target == *target))
    }

    /// Reads every screen, re-probing if one stopped answering or the monitor
    /// layout changed. The flag says the screen list was rebuilt, so callers
    /// must replace their cached levels rather than carrying them across.
    pub fn refresh_levels(&mut self) -> (Vec<ScreenBrightness>, bool) {
        self.refresh_levels_with(Self::follow_monitors, |d| d.retry_screens(true))
    }

    fn refresh_levels_with(
        &mut self,
        follow: impl FnOnce(&mut Self) -> bool,
        retry: impl FnOnce(&mut Self) -> bool,
    ) -> (Vec<ScreenBrightness>, bool) {
        let mut rebuilt = follow(self);
        let mut levels = self.levels();
        if !self.missing_screens(&levels) {
            self.recovery_attempts = 0;
        }
        if !rebuilt && retry(self) {
            rebuilt = true;
            levels = self.levels();
            if !self.missing_screens(&levels) {
                self.recovery_attempts = 0;
            }
        }
        (levels, rebuilt)
    }

    fn chosen_target(&self) -> (Option<bool>, Option<DdcTarget>) {
        (self.chosen.map(|s| matches!(s, Screen::BuiltIn)), self.chosen_key.clone())
    }

    pub fn screens(&self) -> Vec<Screen> {
        screens(self.built_in, self.ddc.len())
    }

    pub fn chosen(&self) -> Option<Screen> {
        self.chosen
    }

    /// The chosen screen's brightness, 0..=1.
    pub fn brightness(&self) -> Option<f32> {
        self.brightness_for(self.chosen?)
    }

    /// A particular screen's brightness, 0..=1.
    pub fn brightness_for(&self, screen: Screen) -> Option<f32> {
        match screen {
            Screen::BuiltIn => self.wmi.as_ref().and_then(|s| wmi_brightness(s).ok()).map(|v| f32::from(v) / 100.0),
            Screen::External(i) => self.ddc.get(i)?.get(),
        }
    }

    /// Every screen that can change, in the same order as `screens`.
    pub fn levels(&self) -> Vec<ScreenBrightness> {
        self.screens().into_iter().map(|screen| ScreenBrightness { screen, brightness: self.brightness_for(screen) }).collect()
    }

    /// Changes the chosen screen only.
    fn set_brightness(&self, v: f32) -> bool {
        let pct = (v.clamp(0.0, 1.0) * 100.0).round() as u8;
        match self.chosen {
            Some(Screen::BuiltIn) => self.wmi.as_ref().is_some_and(|s| wmi_set(s, pct).is_ok()),
            Some(Screen::External(i)) => self.ddc.get(i).is_some_and(|m| m.set(v)),
            None => false,
        }
    }

    pub fn change_brightness(&mut self, target: BrightnessTarget, v: f32, levels: &mut Vec<ScreenBrightness>) -> bool {
        self.change_brightness_with(target, v, levels, Self::follow_monitors, |d| {
            d.recovery_attempts = 0;
            d.retry_screens(true)
        }, Self::set_brightness)
    }

    /// 旧动作在选择目标前就终止，不能借用上次操作的目标重试。
    fn change_brightness_with(
        &mut self,
        target: BrightnessTarget,
        v: f32,
        levels: &mut Vec<ScreenBrightness>,
        follow: impl FnOnce(&mut Self) -> bool,
        retry: impl FnOnce(&mut Self) -> bool,
        mut write: impl FnMut(&Self, f32) -> bool,
    ) -> bool {
        if target.list != self.list || !levels.iter().any(|row| row.screen == target.screen && row.brightness.is_some()) {
            return false;
        }
        // 连续拖动期间接收队列可能一直不空，不能只等定时刷新发现拔屏。
        if matches!(target.screen, Screen::External(_)) && follow(self) {
            *levels = self.levels();
            return false;
        }
        self.chosen = Some(target.screen);
        self.chosen_key = self.chosen_external_key();
        if !write(self, v) {
            let before = self.chosen_target();
            if !retry(self) {
                return false;
            }
            let written = same_target(before, self.chosen_target()) && write(self, v);
            *levels = self.levels();
            if !written {
                return false;
            }
        }
        // 同一物理屏恢复后可能已有新的序号。
        if let Some(entry) = levels.iter_mut().find(|entry| Some(entry.screen) == self.chosen) {
            entry.brightness = Some(v);
        }
        true
    }
}

fn connect() -> Result<IWbemServices> {
    unsafe {
        let loc: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
        let svc = loc.ConnectServer(&BSTR::from(r"root\wmi"), &BSTR::new(), &BSTR::new(), &BSTR::new(), 0, &BSTR::new(), None)?;
        CoSetProxyBlanket(&svc, RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE, None, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE, None, EOAC_NONE)?;
        Ok(svc)
    }
}

fn first(svc: &IWbemServices, query: &str) -> Result<IWbemClassObject> {
    unsafe {
        let it = svc.ExecQuery(&BSTR::from("WQL"), &BSTR::from(query), WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY, None)?;
        let mut row = [None];
        let mut got = 0u32;
        it.Next(WBEM_INFINITE, &mut row, &mut got).ok()?;
        row[0].take().ok_or_else(|| windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL))
    }
}

fn wmi_brightness(svc: &IWbemServices) -> Result<u8> {
    let obj = first(svc, "SELECT CurrentBrightness FROM WmiMonitorBrightness WHERE Active=TRUE")?;
    let mut v = VARIANT::default();
    unsafe { obj.Get(w!("CurrentBrightness"), 0, &mut v, None, None)? };
    u32::try_from(&v).map(|x| x.min(100) as u8)
}

/// A VT_I4 variant (WMI coerces it to the property's integer type).
fn int_variant(v: i32) -> VARIANT {
    let inner = VARIANT_0_0 { vt: VT_I4, wReserved1: 0, wReserved2: 0, wReserved3: 0, Anonymous: VARIANT_0_0_0 { lVal: v } };
    VARIANT { Anonymous: VARIANT_0 { Anonymous: std::mem::ManuallyDrop::new(inner) } }
}

fn wmi_set(svc: &IWbemServices, pct: u8) -> Result<()> {
    unsafe {
        let inst = first(svc, "SELECT * FROM WmiMonitorBrightnessMethods WHERE Active=TRUE")?;
        let mut path = VARIANT::default();
        inst.Get(w!("__PATH"), 0, &mut path, None, None)?;
        let path = BSTR::try_from(&path)?;
        let mut class = None;
        svc.GetObject(&BSTR::from("WmiMonitorBrightnessMethods"), Default::default(), None, Some(&mut class), None)?;
        let class = class.ok_or_else(|| windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL))?;
        let mut def = None;
        class.GetMethod(w!("WmiSetBrightness"), 0, &mut def, std::ptr::null_mut())?;
        let def = def.ok_or_else(|| windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL))?;
        let args = def.SpawnInstance(0)?;
        args.Put(w!("Timeout"), 0, &int_variant(0), 0)?;
        args.Put(w!("Brightness"), 0, &int_variant(i32::from(pct)), 0)?;
        svc.ExecMethod(&path, &BSTR::from("WmiSetBrightness"), Default::default(), None, &args, None, None)
    }
}

/// How an external monitor answered a brightness question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DdcWay {
    /// The high-level `GetMonitorBrightness` / `SetMonitorBrightness` API.
    HighLevel,
    /// Low-level DDC/CI VCP luminance (`0x10`), for monitors (often over
    /// DisplayPort) where the high-level call fails or lacks capabilities data.
    Vcp,
}

/// Outcome of a single DDC/CI brightness query.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProbeReply {
    /// The API call failed (no DDC/CI reply).
    NoReply,
    /// The monitor acknowledged the call, but its range cannot be used.
    Unusable,
    /// The monitor returned a usable `(min, cur, max)` range.
    Usable(u32, u32, u32),
}

impl ProbeReply {
    fn usable(self) -> Option<(u32, u32, u32)> {
        match self {
            ProbeReply::Usable(min, cur, max) => Some((min, cur, max)),
            ProbeReply::NoReply | ProbeReply::Unusable => None,
        }
    }

    fn answered(self) -> bool {
        !matches!(self, ProbeReply::NoReply)
    }
}

/// Physical monitor identity, including its index within `HMONITOR` so
/// monitors grouped under the same `HMONITOR` stay distinguishable.
#[derive(Clone, Debug, PartialEq, Eq)]
struct DdcTarget {
    key: MonitorKey,
    physical_index: usize,
    // 同一逻辑屏下各物理屏共用设备标识，重新枚举后不能仅凭组内序号重放。
    shared: bool,
}

/// One external monitor that speaks DDC/CI, with the range it reported.
struct Ddc {
    target: DdcTarget,
    monitor: PHYSICAL_MONITOR,
    way: Cell<DdcWay>,
    min: Cell<u32>,
    max: Cell<u32>,
    /// What it said when it was looked for, until that is read.
    said: Cell<Option<f32>>,
}

/// MCCS VCP code for display luminance (brightness).
const VCP_LUMINANCE: u8 = 0x10;

/// How long a monitor that was just asked gets before it is asked again: the
/// DDC/CI standard gives it 50 ms.
const DDC_PAUSE: std::time::Duration = std::time::Duration::from_millis(60);

/// Tries a DDC/CI call once, then once more after `pause` when it misses.
fn retry_ddc<T>(mut ask: impl FnMut() -> Option<T>, mut pause: impl FnMut()) -> Option<T> {
    ask().or_else(|| {
        pause();
        ask()
    })
}

/// Picks the high-level brightness API when it answers, otherwise falls back
/// to low-level VCP luminance.
fn choose_ddc<T>(high: impl FnOnce() -> Option<T>, vcp: impl FnOnce() -> Option<T>) -> Option<(DdcWay, T)> {
    high().map(|v| (DdcWay::HighLevel, v)).or_else(|| vcp().map(|v| (DdcWay::Vcp, v)))
}

/// Maps a normalized slider fraction `0..=1` onto `[min, max]`.
fn target_level(min: u32, max: u32, v: f32) -> u32 {
    min + ((max - min) as f32 * v.clamp(0.0, 1.0)).round() as u32
}

/// True only when both targets refer to the exact same physical screen.
fn same_target(before: (Option<bool>, Option<DdcTarget>), after: (Option<bool>, Option<DdcTarget>)) -> bool {
    // 外屏缺少设备标识时，枚举顺序和句柄都不足以证明仍是同一台。
    before == after && match before {
        (Some(true), None) => true,
        (Some(false), Some(target)) => !target.shared && !target.key.device.is_empty(),
        _ => false,
    }
}

/// Where `cur` lies in the range a monitor reported, 0..=1.
fn level(min: u32, cur: u32, max: u32) -> Option<f32> {
    (max > min).then(|| (cur.clamp(min, max) - min) as f32 / (max - min) as f32)
}

fn read_high_level(monitor: &PHYSICAL_MONITOR) -> ProbeReply {
    let (mut min, mut cur, mut max) = (0u32, 0u32, 0u32);
    let ok = unsafe { GetMonitorBrightness(monitor.hPhysicalMonitor, &mut min, &mut cur, &mut max) } != 0;
    if !ok {
        ProbeReply::NoReply
    } else if level(min, cur, max).is_some() {
        ProbeReply::Usable(min, cur, max)
    } else {
        ProbeReply::Unusable
    }
}

fn read_vcp(monitor: &PHYSICAL_MONITOR) -> ProbeReply {
    let (mut cur, mut max) = (0u32, 0u32);
    let ok = unsafe { GetVCPFeatureAndVCPFeatureReply(monitor.hPhysicalMonitor, VCP_LUMINANCE, None, &mut cur, Some(&mut max)) } != 0;
    if !ok {
        ProbeReply::NoReply
    } else if level(0, cur, max).is_some() {
        ProbeReply::Usable(0, cur, max)
    } else {
        ProbeReply::Unusable
    }
}

impl Ddc {
    /// Some monitors don't answer a second question right after the first:
    /// what it said when it was looked for counts once (#273).
    fn get(&self) -> Option<f32> {
        self.said.take().or_else(|| {
            let (min, cur, max) = match self.way.get() {
                DdcWay::HighLevel => read_high_level(&self.monitor).usable()?,
                DdcWay::Vcp => read_vcp(&self.monitor).usable()?,
            };
            self.min.set(min);
            self.max.set(max);
            level(min, cur, max)
        })
    }

    fn set(&self, v: f32) -> bool {
        let pause = || std::thread::sleep(DDC_PAUSE);
        let set_high = || {
            let target = target_level(self.min.get(), self.max.get(), v);
            unsafe { SetMonitorBrightness(self.monitor.hPhysicalMonitor, target) != 0 }.then_some(())
        };
        let set_vcp_with_range = |min: u32, max: u32| {
            let target = target_level(min, max, v);
            unsafe { SetVCPFeature(self.monitor.hPhysicalMonitor, VCP_LUMINANCE, target) != 0 }.then_some(())
        };
        self.said.set(None);
        match self.way.get() {
            DdcWay::HighLevel => {
                if retry_ddc(set_high, pause).is_some() {
                    return true;
                }
                // Read and validate the VCP range before sending a fallback write,
                // so a different range never applies the wrong brightness level.
                let Some((min, _, max)) = retry_ddc(|| read_vcp(&self.monitor).usable(), pause) else {
                    return false;
                };
                if retry_ddc(|| set_vcp_with_range(min, max), pause).is_some() {
                    self.way.set(DdcWay::Vcp);
                    self.min.set(min);
                    self.max.set(max);
                    true
                } else {
                    false
                }
            }
            DdcWay::Vcp => retry_ddc(|| set_vcp_with_range(self.min.get(), self.max.get()), pause).is_some(),
        }
    }
}

impl Drop for Ddc {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyPhysicalMonitors(&[self.monitor]);
        }
    }
}

fn monitors() -> Vec<HMONITOR> {
    unsafe extern "system" fn each(h: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
        let list = unsafe { &mut *(out.0 as *mut Vec<HMONITOR>) };
        list.push(h);
        BOOL(1)
    }
    let mut mons: Vec<HMONITOR> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut mons as *mut _ as isize));
    }
    mons
}

/// A connected monitor's identity: handle plus PnP device ID (read from GDI,
/// without touching DDC/CI) so a swapped monitor is still probed afresh even
/// if Windows reuses the handle.
#[derive(Clone, Debug, PartialEq, Eq)]
struct MonitorKey {
    handle: isize,
    device: String,
}

fn monitor_device_id(h: HMONITOR) -> String {
    unsafe {
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
        if !GetMonitorInfoW(h, &mut mi as *mut _ as *mut _).as_bool() {
            return String::new();
        }
        let mut dev = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        if !EnumDisplayDevicesW(PCWSTR(mi.szDevice.as_ptr()), 0, &mut dev, 0).as_bool() {
            return String::new();
        }
        let len = dev.DeviceID.iter().position(|&c| c == 0).unwrap_or(dev.DeviceID.len());
        String::from_utf16_lossy(&dev.DeviceID[..len])
    }
}

fn connected_monitors() -> Vec<(HMONITOR, MonitorKey)> {
    monitors().into_iter().map(|h| (h, MonitorKey { handle: h.0 as isize, device: monitor_device_id(h) })).collect()
}

/// The least time between two looks for a screen that stopped answering.
const LOOK_AGAIN_SECS: u64 = 30;
const MAX_RECOVERY_ATTEMPTS: u32 = 3;

/// Only re-probe when a previously working screen stopped answering (e.g.
/// stale handle after sleep), not when no screen supported brightness at all.
fn should_look_again(missing: bool, looked: Option<std::time::Instant>, now: std::time::Instant) -> bool {
    missing && looked.is_none_or(|t| now.saturating_duration_since(t) >= std::time::Duration::from_secs(LOOK_AGAIN_SECS))
}

/// A monitor that gave no answer is asked again after this long, once: it may
/// only have been waking up (#413).
const SECOND_CHANCE_MS: u64 = 60_000;

/// A monitor that couldn't be used, since when (ms), and whether that is final
/// while it stays connected.
struct Failed<K> {
    key: K,
    at: u64,
    done: bool,
}

/// Remembers which monitors answered DDC/CI and which failed, across
/// `Display` instances (Quick Controls drops its service on close). A monitor
/// that never supported DDC/CI is skipped while it stays connected, after a
/// second chance: active adapters such as DP-to-VGA blank the screen on every
/// failed `GetMonitorBrightness` query (#85).
struct DdcMemory<K> {
    worked: Vec<K>,
    failed: Vec<Failed<K>>,
}

impl<K> DdcMemory<K> {
    const fn new() -> DdcMemory<K> {
        DdcMemory { worked: Vec::new(), failed: Vec::new() }
    }
}

impl<K: Clone + PartialEq> DdcMemory<K> {
    /// `query` tells what was found, and whether the monitor answered at all:
    /// one that did and can't be used won't change its mind.
    fn probe<T>(&mut self, current: &[K], now_ms: u64, mut query: impl FnMut(&K) -> (Vec<T>, bool)) -> Vec<T> {
        self.worked.retain(|k| current.contains(k));
        self.failed.retain(|f| current.contains(&f.key));
        let mut out = Vec::new();
        for key in current {
            let before = self.failed.iter().position(|f| f.key == *key);
            if before.is_some_and(|i| self.failed[i].done || now_ms.saturating_sub(self.failed[i].at) < SECOND_CHANCE_MS) {
                continue;
            }
            let (found, answered) = query(key);
            if let Some(i) = before {
                self.failed.remove(i);
            }
            if found.is_empty() {
                if !self.worked.contains(key) {
                    self.failed.push(Failed { key: key.clone(), at: now_ms, done: answered || before.is_some() });
                }
            } else {
                if !self.worked.contains(key) {
                    self.worked.push(key.clone());
                }
                out.extend(found);
            }
        }
        out
    }
}

#[derive(Default)]
struct DdcFailures {
    counts: BTreeMap<String, u8>,
    seen: HashSet<String>,
}

fn parse_ddc_failures(text: &str, version: &str) -> Option<BTreeMap<String, u8>> {
    let mut counts = BTreeMap::new();
    let mut lines = text.lines().peekable();
    // The first line is the app version; after an update every skipped monitor gets one more try.
    let retry = lines.next_if(|line| !line.contains('\t')) != Some(version);
    for line in lines {
        let (count, device) = line.split_once('\t')?;
        let count = match count {
            "1" => 1,
            "2" => 2,
            _ => return None,
        };
        let count = if retry { 1 } else { count };
        if device.is_empty() || device.contains(char::is_control) || counts.insert(device.to_owned(), count).is_some() {
            return None;
        }
    }
    Some(counts)
}

fn should_skip_ddc(failures: &DdcFailures, device: &str) -> bool {
    // A second failure only changes what happens on the next start.
    failures.counts.get(device) == Some(&2) && !failures.seen.contains(device)
}

fn remember_ddc_result(failures: &mut DdcFailures, device: &str, answered: bool) -> bool {
    if device.is_empty() {
        return false;
    }
    let first = failures.seen.insert(device.to_owned());
    if answered {
        return failures.counts.remove(device).is_some();
    }
    if first {
        let count = failures.counts.entry(device.to_owned()).or_default();
        *count = (*count + 1).min(2);
    }
    first
}

fn ddc_skip_path() -> std::path::PathBuf {
    crate::config::data_dir().join("ddc-skip.txt")
}

fn read_ddc_failures() -> DdcFailures {
    let counts = std::fs::read_to_string(ddc_skip_path()).ok().and_then(|text| parse_ddc_failures(&text, env!("CARGO_PKG_VERSION")));
    DdcFailures { counts: counts.unwrap_or_default(), seen: HashSet::new() }
}

fn write_ddc_failures(failures: &DdcFailures) -> std::io::Result<()> {
    use std::fmt::Write;

    let path = ddc_skip_path();
    let tmp = path.with_extension("tmp");
    let mut text = String::new();
    let _ = writeln!(text, "{}", env!("CARGO_PKG_VERSION"));
    for (device, count) in &failures.counts {
        let _ = writeln!(text, "{count}\t{device}");
    }
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &path)
}

static DDC_MEMORY: Mutex<Option<(DdcMemory<MonitorKey>, DdcFailures)>> = Mutex::new(None);

fn probe_ddc_monitor(h: HMONITOR, key: &MonitorKey) -> (Vec<Ddc>, Option<bool>) {
    let mut n = 0u32;
    if unsafe { GetNumberOfPhysicalMonitorsFromHMONITOR(h, &mut n) }.is_err() || n == 0 {
        return (Vec::new(), None);
    }
    let mut list = vec![PHYSICAL_MONITOR::default(); n as usize];
    if unsafe { GetPhysicalMonitorsFromHMONITOR(h, &mut list) }.is_err() {
        return (Vec::new(), None);
    }
    let mut out = Vec::new();
    let mut answered = false;
    for (idx, monitor) in list.into_iter().enumerate() {
        if idx > 0 {
            std::thread::sleep(DDC_PAUSE);
        }
        let pause = || std::thread::sleep(DDC_PAUSE);
        // Issue only one high-level query per monitor during probing so active
        // adapters that blank on each failed call (#85) are not triggered twice.
        let high = read_high_level(&monitor);
        answered |= high.answered();
        let found = choose_ddc(
            || high.usable(),
            || {
                pause();
                retry_ddc(
                    || {
                        let reply = read_vcp(&monitor);
                        answered |= reply.usable().is_some();
                        reply.usable()
                    },
                    pause,
                )
            },
        );
        if let Some((way, (min, cur, max))) = found
            && let Some(v) = level(min, cur, max)
        {
            out.push(Ddc {
                target: DdcTarget { key: key.clone(), physical_index: idx, shared: n > 1 },
                monitor,
                way: Cell::new(way),
                min: Cell::new(min),
                max: Cell::new(max),
                said: Cell::new(Some(v)),
            });
        } else {
            unsafe {
                let _ = DestroyPhysicalMonitors(&[monitor]);
            }
        }
    }
    (out, Some(answered))
}

/// Every external monitor that answers a brightness question; the rest
/// (the built-in panel and monitors without DDC/CI) are let go at once and
/// remembered to avoid repeated queries, including across app starts.
fn ddc_screens(connected: &[(HMONITOR, MonitorKey)]) -> Vec<Ddc> {
    let keys: Vec<MonitorKey> = connected.iter().map(|(_, k)| k.clone()).collect();
    let mut state = DDC_MEMORY.lock().unwrap_or_else(|e| e.into_inner());
    let (mem, failures) = state.get_or_insert_with(|| (DdcMemory::new(), read_ddc_failures()));
    let mut changed = false;
    let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount64() };
    let found = mem.probe(&keys, now, |key| {
        if should_skip_ddc(failures, &key.device) {
            return (Vec::new(), true);
        }
        let (found, answered) = connected.iter().find(|(_, k)| k == key).map(|(h, k)| probe_ddc_monitor(*h, k)).unwrap_or_default();
        if let Some(answered) = answered {
            changed |= remember_ddc_result(failures, &key.device, answered);
        }
        (found, answered.unwrap_or(false))
    });
    if changed {
        let _ = write_ddc_failures(failures);
    }
    found
}

#[cfg(test)]
mod screen_tests {
    use super::*;
    use windows::Win32::Foundation::HANDLE;

    #[test]
    fn screens_are_listed_built_in_first() {
        let all = screens(true, 2);
        assert_eq!(all, [Screen::BuiltIn, Screen::External(0), Screen::External(1)]);
        assert_eq!(screens(false, 1), [Screen::External(0)]);
    }

    #[test]
    fn a_monitor_that_fails_ddc_is_skipped_until_disconnected() {
        let mut mem = DdcMemory::new();
        let (hdmi, vga) = (1, 2);
        let mut queried = Vec::new();
        let found = mem.probe(&[hdmi, vga], 0, |&m| {
            queried.push(m);
            (if m == hdmi { vec!["hdmi"] } else { vec![] }, true)
        });
        assert_eq!(found, ["hdmi"]);
        assert_eq!(queried, [hdmi, vga]);

        // Reopening Quick Controls does not query the failing monitor again.
        queried.clear();
        let found = mem.probe(&[hdmi, vga], 10 * SECOND_CHANCE_MS, |&m| {
            queried.push(m);
            (if m == hdmi { vec!["hdmi"] } else { vec![] }, true)
        });
        assert_eq!(found, ["hdmi"]);
        assert_eq!(queried, [hdmi]);

        // Once disconnected, a later monitor on that slot is probed again.
        queried.clear();
        let _ = mem.probe(&[hdmi], 0, |&m| {
            queried.push(m);
            (vec!["hdmi"], true)
        });
        queried.clear();
        let found = mem.probe(&[hdmi, vga], 0, |&m| {
            queried.push(m);
            (vec![m], true)
        });
        assert_eq!(found, [hdmi, vga]);
        assert_eq!(queried, [hdmi, vga]);
    }

    #[test]
    fn a_swapped_monitor_with_the_same_handle_is_probed_again() {
        let mut mem = DdcMemory::new();
        let old = MonitorKey { handle: 2, device: "MONITOR\\OLD".into() };
        let new = MonitorKey { handle: 2, device: "MONITOR\\NEW".into() };
        assert!(mem.probe(std::slice::from_ref(&old), 0, |_| (Vec::<&str>::new(), true)).is_empty());
        let mut probed = false;
        let found = mem.probe(std::slice::from_ref(&new), 0, |_| {
            probed = true;
            (vec!["ddc"], true)
        });
        assert!(probed);
        assert_eq!(found, ["ddc"]);
    }

    #[test]
    fn a_previously_working_monitor_is_not_permanently_skipped_after_a_miss() {
        let mut mem = DdcMemory::new();
        assert_eq!(mem.probe(&[1], 0, |_| (vec!["ok"], true)), ["ok"]);
        // A transient miss (for instance waking from sleep) still retries next time.
        assert!(mem.probe(&[1], 0, |_| (Vec::<&str>::new(), false)).is_empty());
        let mut retried = false;
        let found = mem.probe(&[1], 0, |_| {
            retried = true;
            (vec!["back"], true)
        });
        assert!(retried);
        assert_eq!(found, ["back"]);
    }

    #[test]
    fn a_monitor_that_gave_no_answer_gets_one_more_chance_a_minute_later() {
        // How often it is asked, looked for at these times (s).
        let asked = |times: &[u64], answers: &[(bool, bool)]| {
            let (mut mem, mut n) = (DdcMemory::new(), 0);
            let found: Vec<bool> = times
                .iter()
                .map(|s| {
                    !mem.probe(&[1], s * 1000, |_| {
                        let (works, answered) = answers[n];
                        n += 1;
                        (if works { vec!["it"] } else { vec![] }, answered)
                    })
                    .is_empty()
                })
                .collect();
            (n, found)
        };
        let (no, yes, useless) = ((false, false), (true, true), (false, true));
        // Waking up the first time: there the second.
        assert_eq!(asked(&[0, 30, 61, 62], &[no, yes, yes]), (3, vec![false, false, true, true]));
        // Silent twice: left alone, for the sake of adapters that blank (#85).
        assert_eq!(asked(&[0, 61, 200, 9000], &[no, no]), (2, vec![false; 4]));
        // It answered, but has no brightness: once is enough.
        assert_eq!(asked(&[0, 61, 9000], &[useless]), (1, vec![false; 3]));
    }

    #[test]
    fn ddc_failure_file_requires_valid_unique_entries() {
        let counts = parse_ddc_failures("1.0\r\n1\tMONITOR\\ONE\r\n2\tMONITOR\\TWO\n", "1.0").unwrap();
        assert_eq!(counts, BTreeMap::from([("MONITOR\\ONE".into(), 1), ("MONITOR\\TWO".into(), 2)]));
        assert_eq!(parse_ddc_failures("", "1.0"), Some(BTreeMap::new()));
        for bad in ["1.0\ngarbled", "1.0\n2\t", "1.0\n3\tMONITOR\\ONE", "1.0\n1\tMONITOR\\ONE\tbad", "1.0\n2\tA\n1\tA"] {
            assert_eq!(parse_ddc_failures(bad, "1.0"), None);
        }
    }

    #[test]
    fn ddc_update_gives_skipped_monitors_one_more_try() {
        let text = "1.0\n2\tMONITOR\\ONE\n1\tMONITOR\\TWO\n";
        let same = parse_ddc_failures(text, "1.0").unwrap();
        assert_eq!(same, BTreeMap::from([("MONITOR\\ONE".into(), 2), ("MONITOR\\TWO".into(), 1)]));
        let device = "MONITOR\\ONE";
        assert!(should_skip_ddc(&DdcFailures { counts: same, seen: HashSet::new() }, device));

        let newer = parse_ddc_failures(text, "1.1").unwrap();
        assert_eq!(newer, BTreeMap::from([("MONITOR\\ONE".into(), 1), ("MONITOR\\TWO".into(), 1)]));
        let mut run = DdcFailures { counts: newer, seen: HashSet::new() };
        assert!(!should_skip_ddc(&run, device));
        // One more failure after the update skips it again from the next start.
        assert!(remember_ddc_result(&mut run, device, false));
        assert!(should_skip_ddc(&DdcFailures { counts: run.counts, seen: HashSet::new() }, device));

        // A file from before versions were saved counts as an older version.
        assert_eq!(parse_ddc_failures("2\tMONITOR\\ONE\n", "1.0"), Some(BTreeMap::from([(device.into(), 1)])));
    }

    #[test]
    fn ddc_skips_only_after_two_separate_failed_runs() {
        let device = "MONITOR\\TEST";
        let mut run = DdcFailures::default();
        assert!(!should_skip_ddc(&run, device));
        assert!(remember_ddc_result(&mut run, device, false));
        assert!(!remember_ddc_result(&mut run, device, false));
        assert_eq!(run.counts.get(device), Some(&1));

        let mut run = DdcFailures { counts: run.counts, seen: HashSet::new() };
        assert!(!should_skip_ddc(&run, device));
        assert!(remember_ddc_result(&mut run, device, false));
        assert!(!should_skip_ddc(&run, device));

        let run = DdcFailures { counts: run.counts, seen: HashSet::new() };
        assert!(should_skip_ddc(&run, device));
        assert!(!should_skip_ddc(&run, "MONITOR\\OTHER"));
        assert!(!should_skip_ddc(&run, ""));
    }

    #[test]
    fn ddc_answers_clear_failures_and_empty_ids_are_ignored() {
        let device = "MONITOR\\TEST";
        let mut run = DdcFailures { counts: BTreeMap::from([(device.into(), 1)]), seen: HashSet::new() };
        assert!(remember_ddc_result(&mut run, device, false));
        assert!(remember_ddc_result(&mut run, device, true));
        assert!(!remember_ddc_result(&mut run, device, false));
        assert!(!remember_ddc_result(&mut run, "", false));
        assert!(run.counts.is_empty());
    }

    #[test]
    fn a_monitor_is_not_asked_again_right_after_it_was_found() {
        let mut d = two_externals(0.3, 0.7);
        d.chosen = Some(Screen::External(1));
        d.chosen_key = d.chosen_external_key();
        assert_eq!(d.brightness(), Some(0.7));
        // From then on it is asked.
        assert_eq!(d.brightness(), None);
    }

    #[test]
    fn all_supported_screens_report_their_own_levels() {
        let mut d = two_externals(0.3, 0.7);
        d.chosen = Some(Screen::External(1));
        d.chosen_key = None;
        assert_eq!(
            d.levels(),
            [
                ScreenBrightness { screen: Screen::External(0), brightness: Some(0.3) },
                ScreenBrightness { screen: Screen::External(1), brightness: Some(0.7) },
            ]
        );
        assert_eq!(d.brightness_for(Screen::External(1)), None, "the cached reply is used once");
    }

    #[test]
    fn an_unusable_reply_still_counts_as_an_answer() {
        assert!(!ProbeReply::NoReply.answered());
        assert!(ProbeReply::Unusable.answered());
        assert_eq!(ProbeReply::Unusable.usable(), None);
        assert!(ProbeReply::Usable(0, 50, 100).answered());
        assert_eq!(ProbeReply::Usable(0, 50, 100).usable(), Some((0, 50, 100)));
    }

    #[test]
    fn recovery_refuses_to_replay_a_write_onto_another_monitor() {
        let a = DdcTarget { key: MonitorKey { handle: 1, device: "MONITOR\\A".into() }, physical_index: 0, shared: false };
        let a_sibling = DdcTarget { physical_index: 1, shared: true, ..a.clone() };
        let b = DdcTarget { key: MonitorKey { handle: 2, device: "MONITOR\\B".into() }, physical_index: 0, shared: false };
        assert!(same_target((Some(false), Some(a.clone())), (Some(false), Some(a.clone()))));
        assert!(!same_target((Some(false), Some(a.clone())), (Some(false), Some(a_sibling))));
        assert!(!same_target((Some(false), Some(a)), (Some(false), Some(b))));
        assert!(same_target((Some(true), None), (Some(true), None)));
        assert!(!same_target((Some(true), None), (Some(false), None)));
        assert!(!same_target((None, None), (None, None)));
        assert!(!same_target((Some(false), None), (Some(false), None)));
        let unknown = DdcTarget { key: MonitorKey { handle: 1, device: String::new() }, physical_index: 0, shared: false };
        assert!(!same_target((Some(false), Some(unknown.clone())), (Some(false), Some(unknown))));
    }

    // 虚拟外屏使用无效句柄，缓存耗尽后模拟读失败（#273）。写入由回调记录。
    fn external(id: &str, level: f32) -> Ddc {
        Ddc {
            target: DdcTarget { key: MonitorKey { handle: 1, device: id.into() }, physical_index: 0, shared: false },
            monitor: PHYSICAL_MONITOR { hPhysicalMonitor: HANDLE(0xFFFF as *mut _), ..Default::default() },
            way: Cell::new(DdcWay::HighLevel),
            min: Cell::new(0),
            max: Cell::new(100),
            said: Cell::new(Some(level)),
        }
    }

    fn two_externals(a: f32, b: f32) -> Display {
        let mut display = Display {
            list: ScreenListId::new(),
            wmi: None,
            built_in: false,
            ddc: Vec::new(),
            chosen: None,
            chosen_key: None,
            monitors: Vec::new(),
            known: Vec::new(),
            looked: None,
            recovery_attempts: 0,
        };
        display.replace_external_screens(vec![external("A", a), external("B", b)]);
        display
    }

    #[test]
    fn unplugging_during_a_drag_rejects_the_move_and_release_before_writing() {
        let mut d = two_externals(0.8, 0.3);
        let mut levels = d.levels();
        let old = d.list_id().target(Screen::External(0));
        assert!(!d.change_brightness_with(old, 0.1, &mut levels, |d| {
            d.replace_external_screens(vec![external("B", 0.3)]);
            true
        }, |_| panic!("must not retry"), |_, _| panic!("must not write")));
        assert_eq!(levels, [ScreenBrightness { screen: Screen::External(0), brightness: Some(0.3) }]);
        assert!(!d.change_brightness_with(old, 0.05, &mut levels, |_| false, |_| panic!("stale retry"), |_, _| panic!("stale release")));
        let current = d.list_id().target(Screen::External(0));
        assert_ne!(current, old);
        assert!(d.change_brightness_with(current, 0.6, &mut levels, |_| false, |_| false, |d, v| {
            assert_eq!(d.chosen_external_key().unwrap().key.device, "B");
            assert_eq!(v, 0.6);
            true
        }));
        assert_eq!(levels[0].brightness, Some(0.6));
    }

    #[test]
    fn failed_write_followed_by_release_cannot_change_the_replacement_screen() {
        let mut d = two_externals(0.8, 0.3);
        let old = d.list_id().target(Screen::External(0));
        let mut levels = d.levels();
        let mut attempts = Vec::new();
        let mut write = |d: &Display, _| {
            attempts.push(d.chosen_external_key().unwrap().key.device);
            false
        };
        assert!(!d.change_brightness_with(old, 0.12, &mut levels, |_| false, |d| {
            d.replace_external_screens(vec![external("B", 0.3)]);
            true
        }, &mut write));
        assert!(!d.change_brightness_with(old, 0.05, &mut levels, |_| false, |_| false, &mut write));
        assert_eq!(attempts, ["A"]);
        assert_eq!(levels[0].brightness, Some(0.3));
    }

    #[test]
    fn a_shared_monitor_id_does_not_identify_a_replacement_in_the_same_position() {
        let mut d = two_externals(0.8, 0.3);
        d.ddc[0].target.shared = true;
        let target = d.list_id().target(Screen::External(0));
        let mut levels = d.levels();
        let mut attempts = 0;
        assert!(!d.change_brightness_with(target, 0.05, &mut levels, |_| false, |d| {
            let mut replacement = external("A", 0.4);
            replacement.target.shared = true;
            d.replace_external_screens(vec![replacement]);
            true
        }, |_, _| {
            attempts += 1;
            false
        }));
        assert_eq!(attempts, 1);
        assert_eq!(levels[0].brightness, Some(0.4));
    }

    #[test]
    fn a_retry_follows_the_physical_screen_and_updates_only_its_new_row() {
        let mut d = two_externals(0.8, 0.3);
        let mut levels = d.levels();
        let old = d.list_id().target(Screen::External(0));
        let mut attempts = Vec::new();
        assert!(d.change_brightness_with(old, 0.15, &mut levels, |_| false, |d| {
            d.replace_external_screens(vec![external("B", 0.3), external("A", 0.8)]);
            true
        }, |d, _| {
            attempts.push(d.chosen_external_key().unwrap().key.device);
            attempts.len() == 2
        }));
        assert_eq!(attempts, ["A", "A"]);
        assert_eq!(d.chosen(), Some(Screen::External(1)));
        assert_eq!(levels[0].brightness, Some(0.3));
        assert_eq!(levels[1].brightness, Some(0.15));
    }

    #[test]
    fn a_working_screen_that_stops_answering_is_retried_after_the_cooldown() {
        let mut d = two_externals(0.8, 0.3);
        d.monitors = d.ddc.iter().map(|monitor| monitor.target.key.clone()).collect();
        d.replace_external_screens(vec![external("B", 0.3)]);
        let now = std::time::Instant::now();
        let mut attempts = 0;
        let (levels, rebuilt) = d.refresh_levels_with(
            |_| false,
            |d| {
                d.retry_screens_at(true, now, |d| {
                    attempts += 1;
                    d.replace_external_screens(vec![external("A", 0.8), external("B", 0.3)]);
                })
            },
        );
        assert!(rebuilt);
        assert_eq!(attempts, 1);
        assert_eq!(levels.len(), 2);
        assert_eq!(levels[0].brightness, Some(0.8));
        assert_eq!(d.recovery_attempts, 0, "a successful read starts a fresh budget");
        assert!(d.known.iter().all(|target| d.ddc.iter().any(|monitor| monitor.target == *target)));
    }

    #[test]
    fn automatic_recovery_stops_after_three_tries_and_when_the_monitor_disconnects() {
        let mut d = two_externals(0.8, 0.3);
        d.monitors = d.ddc.iter().map(|monitor| monitor.target.key.clone()).collect();
        d.replace_external_screens(vec![external("B", 0.3)]);
        let start = std::time::Instant::now();
        let mut attempts = 0;
        for i in 0..5 {
            let now = start + std::time::Duration::from_secs(i * (LOOK_AGAIN_SECS + 1));
            let (_, rebuilt) = d.refresh_levels_with(|_| false, |d| {
                d.retry_screens_at(true, now, |_| attempts += 1)
            });
            assert_eq!(rebuilt, i < u64::from(MAX_RECOVERY_ATTEMPTS));
        }
        assert_eq!(attempts, MAX_RECOVERY_ATTEMPTS);

        // 真正拔掉后不再把旧设备算作待恢复；再次接入可获得新的重试额度。
        d.monitors.retain(|key| key.device == "B");
        d.replace_external_screens(vec![external("B", 0.3)]);
        assert_eq!(d.known.len(), 1);
        assert_eq!(d.known[0].key.device, "B");
        d.monitors = d.ddc.iter().map(|monitor| monitor.target.key.clone()).collect();
        d.recovery_attempts = 0;
        d.looked = None;
        d.replace_external_screens(vec![external("B", 0.3), external("A", 0.8)]);
        assert_eq!(d.known.len(), 2);
        assert!(d.known.iter().all(|target| d.ddc.iter().any(|monitor| monitor.target == *target)));
    }

    #[test]
    fn target_level_scales_against_the_active_range() {
        assert_eq!(target_level(0, 100, 0.5), 50);
        assert_eq!(target_level(0, 200, 0.5), 100);
        assert_eq!(target_level(20, 120, 0.25), 45);
    }

    #[test]
    fn a_ddc_query_retries_once_after_a_pause() {
        let mut tries = 0;
        let mut pauses = 0;
        let got = retry_ddc(
            || {
                tries += 1;
                (tries == 2).then_some(42)
            },
            || pauses += 1,
        );
        assert_eq!((got, tries, pauses), (Some(42), 2, 1));
    }

    #[test]
    fn vcp_luminance_is_used_when_high_level_brightness_fails() {
        let got = choose_ddc(|| Some((0, 50, 100)), || panic!("vcp should not run"));
        assert_eq!(got, Some((DdcWay::HighLevel, (0, 50, 100))));
        let got = choose_ddc(|| None, || Some((0, 75, 100)));
        assert_eq!(got, Some((DdcWay::Vcp, (0, 75, 100))));
        let got = choose_ddc(|| None::<(u32, u32, u32)>, || None);
        assert_eq!(got, None);
    }

    #[test]
    fn look_again_waits_for_a_missing_screen_and_its_cooldown() {
        let now = std::time::Instant::now();
        let old = now - std::time::Duration::from_secs(LOOK_AGAIN_SECS);
        let recent = now - std::time::Duration::from_secs(LOOK_AGAIN_SECS - 1);
        assert!(!should_look_again(false, None, now));
        assert!(!should_look_again(false, Some(old), now));
        assert!(should_look_again(true, None, now));
        assert!(!should_look_again(true, Some(recent), now));
        assert!(should_look_again(true, Some(old), now));
    }

    #[test]
    #[ignore = "reads this PC's screens"]
    fn live_the_screens_say_their_brightness() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let mut d = Display::new(ScreenListId::new());
        println!("{:?}, chosen {:?}: {:?}", d.screens(), d.chosen(), d.brightness());
        let first = d.brightness().expect("a screen that says its brightness");
        assert!((0.0..=1.0).contains(&first));
        d.looked = None;
        assert!(d.retry_screens(true));
        assert_eq!(d.brightness(), Some(first));
    }
}
