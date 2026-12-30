# PixelPerch TODO

Working list for the asks from the user, plus user-facing issues found
in a read-only review. Keep this file true after every small step; one
logical step, one Git commit. Do not mix unrelated changes into a commit.

Repo: `E:/DoAnything/PixelPerch` (origin `https://github.com/38260/PixelPerch`),
branch `main`, starting from `c466f14` (PixelPerch 1.4.2). The cloned working
tree started clean.

## Status

- `[ ]` pending
- `[~]` in progress
- `[x]` done

## Current scope (asked by the user)

### 1. Search in the Settings window

Assumed meaning: a global search across all PixelPerch Settings pages. Confirm
if the user meant another settings surface.

Current state: the Settings window has 12 pages of cards and no search field.
`Win::handle` handles mouse, wheel and timers, not keyboard or IME messages.
`ui::field::Field` is the existing one-line field and Task Manager already
uses it for search.

Steps:

- [ ] 1.1 Add pure search logic: match a query against page title, row label
      and description, ignoring case; return (page, row) hits in page order.
      Keep it independent of drawing and add unit tests.
- [ ] 1.2 Add the search field to the Settings window and wire keyboard and
      IME input (WM_CHAR, WM_KEYDOWN, composition/request messages and the
      text cursor; Esc clears or leaves, Ctrl+Backspace deletes a word).
- [ ] 1.3 Show search results grouped by page. Clicking a result opens its
      page, scrolls the matched row into view and lights it. Empty query
      shows the normal page; no hit shows a short message.
- [ ] 1.4 Add all new visible strings to the 14 language files and regenerate
      `src/i18n/lang/keys.txt` (NP_WRITE_KEYS=1 cargo test keys_txt).
- [ ] 1.5 Stop the sidebar from clipping at the minimum window height so the
      last pages stay reachable; cover with a test.
- [ ] 1.6 Verify drawing/interaction with tests and screenshots; run task 1
      checks and update docs (`CLAUDE.md`, and `README.md` if user-facing).

Acceptance: typing finds settings on every page, clicking a hit lands on the
right row, keyboard works for the field, all pages remain reachable at the
minimum size, and no existing Settings behaviour changes with an empty query.

### 2. Icons for websites added in the AI tab

Current state: user-added websites use `Face::Site` and always draw the
placeholder `GLYPH_SITE`; there is no favicon fetch or cache. Existing pieces
to reuse: `net::Net::bytes` / `net::spawn`, `render::image::decode_pixels`,
`upload_pbgra` and the `AppEvent::AppIcon` pattern. Note: `CLAUDE.md` line 475
records that downloaded website icons (#249) was declined before; changing
that decision must be written down in `CLAUDE.md`.

Steps:

- [ ] 2.1 Add site-icon key and cache-name helpers (host normalized, no path
      traversal) with tests.
- [ ] 2.2 Add the background fetch: try the site's own `/favicon.ico`; on
      failure fetch the page and parse `<link rel="...icon..." href="...">`,
      resolving relative addresses. Cap size, time and only talk to the
      site itself (no third-party icon service). Unit-test URL candidates and
      HTML/link parsing.
- [ ] 2.3 Cache icons under `data/favicons` and in memory; decode with WIC,
      resize, upload on the UI thread. On any failure keep the placeholder;
      log once and don't block the UI.
- [ ] 2.4 Deliver the icon through a cross-thread event, redraw the AI panel,
      request icons when the AI tab opens, and draw the site's bitmap for
      `Face::Site`.
- [ ] 2.5 Docs: add the site request to `README.md` "What goes online" and
      the cache to "Your data"; update `PRIVACY.md`; revise the #249 decision
      in `CLAUDE.md`.
- [ ] 2.6 Verify task 2 with unit tests and an AI tab drawing test; note what
      couldn't be tested without a live site.

Acceptance: a website added to the AI tab shows its own icon once fetched and
cached, falls back to the placeholder offline, and never writes outside
`data/favicons` or contacts a third party.

### 3. App icons missing in the bottom dock (taskbar)

Reported by the user: no app icons show in the bottom dock. Needs exact
details before changing code. Current icon chain: `task_cells` ->
`icon_sources` -> `IconCache::get` -> window/file/shell icon ->
`--icons` helper process (with main-process fallback) -> `upload_pbgra` ->
`bar::task` draws the bitmap or `GLYPH_APP` when none. No obvious total
failure is visible in the read-only pass.

Steps:

- [ ] 3.0 Reproduce and record: which apps (all or some), Windows 10 or 11,
      installed or portable, blank placeholder glyph or no drawing, and
      whether `--icons` helper or icon reads fail. User input needed.
- [ ] 3.1 Fix the root cause in the failing stage of the chain (icon source,
      cache/retry, helper/fallback, upload or draw).
- [ ] 3.2 Add a regression test for the fixed stage, update docs and verify.

Acceptance: app buttons on the dock show their icons for the reported cases,
with no worse behaviour for apps that have no icon at all.

### 5. Files in folders: sorting and dragging (File shelf)

User item 5 (`文件夹里的文件没有分类和拖动功能`). Surface confirmed: the
File shelf tab (`src/shelf/`, "File shelf" / "文件架"). The Space folder preview
is not in scope for now.

- File shelf tab (`src/shelf/`, shown as "File shelf" / "文件架"): keeps paths
  of files dropped on the island. Tiles are in insertion order only; there
  are no categories, groups, sort controls or drag-to-reorder. Dragging a tile
  out to Explorer works already (hold and move, with the Copy/Move switch);
  the tile itself only opens/removes/shows in folder.

Design to confirm in 5.0:
- Recommended: user-named groups (分类) shown in the shelf; drag a tile
  inside a group to reorder it, or onto another group to move it; group chips
  switch what shows. Order and group are kept in `data/shelf.json`; old files
  load as one ungrouped list. Keep drag-out to Explorer (hold and move,
  Copy/Move), click-to-show-in-folder and × remove.
- Alternative: automatic groups by file kind with a sort choice (name / kind
  / added), without manual groups.

Steps:
- [ ] 5.0 Confirm the design above: manual groups + drag to reorder or move
      between groups is the recommendation; automatic kind groups + sort
      choices is the alternative.
- [ ] 5.1 Add a pure model for categories/sort and state transitions, with
      tests (keeps `data/shelf.json` readable from older versions and leaves
      paths untouched).
- [ ] 5.2 Draw and interact: category groups or tabs, drag-to-reorder with a
      clear drop target, persist changes, and keeep the existing click,
      × and open-in-folder actions working.
- [ ] 5.3 Add all new visible words to the 14 language files and regenerate
      `keys.txt`; update `CLAUDE.md` and `README.md` (File shelf section).
- [ ] 5.4 Add drawing/hit tests, run task checks, update this file.

Acceptance (to refine after 5.0): files can be sorted or grouped on the
shelf, can be dragged to their new place, the order survives a restart, and
no existing shelf behaviour is lost.
### 6. Island's gap from the top: break the 24 cap

User item 6 ("设置里调整胶囊与顶部距离上限有限，要能打破上限").

Current state: the only cap is the Settings slider for `[island] top_offset`:
`slider("island", "top_offset", 0.0, 24.0, 1.0, ...)` in
`src/settings/model.rs:286` (shown as "Gap from top" / "与顶部的间距", floating
shape only; ignored when hanging). The config parser takes any `f32`, so a
hand-edited `config.toml` can already exceed 24, but the Settings slider can't
reach past 24 and `widgets::slider` clamps the drawn fraction. `layout.rs:136`
places the island at `monitor.top + top_offset * scale` with no further cap,
so a very large value would push the pill off the bottom of the screen.

Plan (recommended):
- Let the row accept values beyond 24: add an editable number value (or
  +/- step) next to the slider, and extend the slider's drag range to the
  monitor's height (or a wide range) so the cap is the screen, not 24.
- Keep `top_offset` as a non-negative finite number; bound it so the closed
  pill can still be reached (monitor height minus pill height), and show a
  short note or clamp only if it would leave the screen, not at the old 24.
- Range changes affect drawing and slider math only; the config key and
  `config.toml` format stay unchanged.
- Add tests: values over 24 parse and round-trip, layout puts the pill at the
  right place, slider/max drawing stays inside the card, numeric entry accepts
  big values and rejects negative/NaN.
- Update `CLAUDE.md`/`README.md` if the range comment changes; add new words
  to the 14 language files if a hint is added.

Steps:
- [ ] 6.0 Confirm: exact numeric entry + wider slider (recommended), or only
      raising the slider max to a wider constant. Decide the safe upper bound.
- [ ] 6.1 Implement range/input and layout safety with pure tests.
- [ ] 6.2 Wire the Settings UI, i18n keys if needed, update docs and verify.

Acceptance: the user can set a top gap above 24 from Settings, the island
lands at that distance on the screen, and it can still be brought back.
### 7. Hide unused built-in assistants in Settings -> AI

Asked: "设置里的AI默认那些用不到的可以选择隐藏".

Current state: the code already has this path in 1.4.2:
- `Control::AiAssistants` is the Settings -> AI -> "Assistants" block
  (`src/settings/model.rs:626`). `draw_assistants` draws every built-in and
  own assistant; built-ins are chips lit when shown, and clicking one sends
  `AppsHit::Show(link.id, !shown)` (`src/settings/apps.rs:73`).
- `on_apps` calls `hidden_after` and writes `[ai] hidden` to `config.toml`
  (`src/settings/window.rs:789`), which `tiles()` filters out of the AI tab
  (`src/ai/mod.rs:132`). Clicking again shows it. The last shown tile is kept.
So either the user's build lacks it/broke, it isn't discoverable, or they want
a different behaviour.

Steps:
- [ ] 7.0 Find which of these is meant: (a) a bug: clicking does not hide in
      the user's build (record version and what happens), (b) improve
      discoverability: an explicit "Hide" / "Show" mark, hide all unused, or
      checkbox on each built-in, or (c) another surface (AI tab itself vs
      Settings). User input needed.
- [ ] 7.1 Implement the confirmed fix/improvement (if a bug, start with
      reproducing the click path and `[ai] hidden` write).
- [ ] 7.2 Tests: hidden list round-trip, tile filtering, hits and state
      drawing; update docs/i18n if wording/actions change; verify.

Acceptance: in Settings -> AI the user can clearly hide every unused built-in
assistant, and hidden ones stay hidden after a restart while still being
re-showable.
### 8. Popup when a Bluetooth device connects (closed: user saw it)

Asked: "交互的时候比如我蓝牙连接到某个设备，也能弹窗显示，这个现在有吗".

Current state: yes, already in 1.4.2.
- Settings -> Popups has "Bluetooth devices" (default ON, `popups.bluetooth`)
  and "Bluetooth devices disconnecting" (default OFF, `bluetooth_gone`)
  (`src/config/mod.rs:395`, `src/settings/model.rs:333`).
- `BluetoothWatch` watches paired Classic/LE devices and sends
  `AppEvent::BluetoothConnected { name, battery }` (and Disconnected when
  enabled) (`src/popups/sources.rs:302`).
- `App::on_event` turns it into `PopupKind::Bluetooth { name, battery }`
  (`src/app.rs:1940`), drawn with the device icon, name, "Connected" and
  battery for the longer popup time (`src/popups/mod.rs:198`).
- The watcher starts when either Bluetooth popup is on
  (`src/app.rs:815`), so enabling it later works too.

Resolved: the user confirmed they saw the popup ("没事了，我看到了"); no
code change. (The top suspect found in the read pass still stands for a
future bug: `push_popup` drops short popups while the island is expanded,
paused or hidden because only Reminder/Rate `can_wait`.)
### 9. Dynamic island: optional customisation (user wrote 8 again; old 8 closed)

Asked: "这个灵动岛也要可选自定义东西".

Current state:
- Settings -> Tabs already switches each of the 15 tabs on and off; order
  lives in `[panels]` (`PANELS` in `src/config/mod.rs:307`). There is no drag
  reorder in Settings; `with_panel` only reinserts a re-enabled tab at its
  usual place.
- Quick Controls tiles are built-in and fixed (`src/controls/panel.rs`);
  there is no user-added quick control.
- The AI tab has its own hide/add path (task 2/7); there is no general
  plugin/custom-widget system (plugins and a widget ecosystem were declined
  in `CLAUDE.md`).

Needs the user to pick what "自定义东西" means (with one concrete example):
- (a) reorder the island's tab row by drag and choose which tabs show;
- (b) add own quick actions/links/apps (a home or shortcuts tab);
- (c) hide/choose more built-in items, like AI assistants: tabs, quick
  control tiles, widget rows;
- (d) more of the island's own look: colour, shape, items shown while closed;
- (e) something else: name it.

Steps:
- [ ] 9.0 Clarify with the user (one concrete example and which surface).
- [ ] 9.1 Write the agreed design: config keys, defaults, old-config
      migration, draw/hit, privacy if any, and the tests to add.
- [ ] 9.2 Implement in small commits with tests, i18n and docs; verify.

Acceptance: to set after 9.0: the user can choose/add/customise the named
island items, and the choice survives a restart.
### 10. Unread notifications: hover opens the tab, icon on the closed island (user item 9)

Asked: "如果有未读的通知，应该鼠标移到上面就能显示通知那一页。然后灵动岛未读通知也要用图标展示".

Current state:
- `NotifPanel` keeps `unread` and the closed island shows it via
  `strip_indicator` -> `unread_badge` ("1".."9+") (`src/notifications/panel.rs:120`,
  `:595`). `draw_indicator` draws an accent pill with the number and ignores
  the glyph (`src/app.rs:487`), so there is no bell/icon on the island.
- The badge shows in the idle clock (`SizeClass::Idle`, `src/app.rs:1359`), in
  a live clock middle and in closed/music without live (`:1389`); not on a
  slim line and not while music shows its title/artist.
- Hover opens via `open_from_closed` (`src/app.rs:1619`): it uses
  `pick_first_tab` + `tab_on_open`; a Notification popup opens Notifications
  (`tab_on_open`, `:572`), otherwise it stays on the last tab (or Calendar for
  empty Music). Unread notifications alone do not select Notifications.
- Opening the tab sets `unread = 0` (`NotifPanel::on_open`,
  `src/notifications/panel.rs:404`).

Steps:
- [ ] 10.1 Add a pure "tab to open" rule: current Notification popup >
      unread notifications (when the Notifications tab is in `[panels]`) >
      existing Music/Calendar/last-tab fallback. Expose `has_unread` from the
      panel trait and test the priority in `app.rs`.
- [ ] 10.2 Draw a bell/notification icon with the count on the closed island
      in all idle forms that have room (idle clock, closed music without live,
      live title/clock where it fits; decide whether slim-line keeps a dot).
      Keep the "9+" cap, don't overflow or steal the clock, and cover long
      dates/times and narrow closed width.
- [ ] 10.3 Verify: hover opens Notifications when unread, clears the badge,
      opening normally still picks the last tab; add/update drawing tests and
      docs (`README.md`/`CLAUDE.md`: count -> icon + count).

Acceptance: with unread notifications, hovering the closed island opens the
Notifications tab; the closed island shows a notification icon (with count)
in its idle forms, and both disappear once the tab is opened.
### 11. Notification popup time: user setting (user item 10)

Asked: "来的通知灵动岛支持自己设置显示时间".

Current state:
- New notifications use `PopupKind::Notification` and a fixed `LONG_MS` of
  3000 ms (`src/popups/mod.rs:45`, `:54`); the general popup time slider
  (`popups.duration_ms`, default 1500, range 800..5000 ms in Behavior,
  `src/settings/model.rs:320`) does not change it.
- `PopupsCfg` already has the global `duration_ms` (`src/config/mod.rs:390`);
  old configs get defaults for new keys because of `#[serde(default)]`.

Plan (recommended):
- User feedback: the current fixed 3 s is too fast ("现在的 太快了就回去了"). Use a new default of 5000 ms (still adjustable down to 1 s) so notifications keep
  their own time apart from volume/caps-lock popups; document the new default.
- Thread it through `push_popup` / `PopupQueue::push` into
  `PopupKind::duration` for `Notification` only (keep other fixed events as
  they are); tests for default and custom time, and waiting/back-to-back
  deadlines.
- Settings -> Popups: add a "Notification popup time" slider, say 1..15 s
  (1000..15000 ms, step 500 or 1 s), with a short reason line; all 14
  language files get the new words, then regenerate `keys.txt`.
- Docs: `README.md` "Your data"/Popups and `CLAUDE.md` if it mentions the
  fixed 3 s; export/restore keeps the key because it is in config.

Alternative: let the existing general "Popup time" apply to notifications too;
cheaper, but then reading a notification and a volume flash share one limit.

Steps:
- [ ] 11.0 Confirm: separate notification time (recommended) vs reusing the
      general popup time; confirm range.
- [ ] 11.1 Config + `PopupKind` duration plumbing with unit tests.
- [ ] 11.2 Settings slider + 14-language words + model tests.
- [ ] 11.3 Docs and verification (timer end, queue advance, old config).

Acceptance: a user-set notification time is saved in `config.toml`, survives
a restart/backup, and changing it changes how long a new notification stays
in the island without changing other popups.
### 12. Todo: turn automatic time recognition on/off in Settings (new ask)

Asked: "应用的待办自动识别时间，应该在设置里支持自己打开关闭".

Current state:
- Adding a task always runs `todo::parse`, which calls `words::read` and
  turns "pay rent friday", "明天下午3点开会" etc. into a due date
  (`src/todo/mod.rs:25`, `src/todo/panel.rs:123`). There is no `[todo]`
  config section and no Settings switch for it.
- Existing tasks with dates and reminders keep their dates; the parser is
  only used when adding/previewing a task.

Plan (recommended):
- Add a new `[todo] auto_time` (bool, default true) section (`TodoCfg` with
  `serde(default)` so old configs read the default and the key round-trips
  through backups).
- When off: adding a task keeps the typed text as-is without a due date, and
  the little date preview above the field is hidden. When on: unchanged
  current behaviour (also Chinese/Japanese/Korean/Turkish rules).
- Gate `todo::parse` (pure `auto_time: bool` argument) and cover callers and
  tests: off = due None for time-like words, on = existing tests stay.
- Settings: add one switch, recommended in Tabs near other tab options (or
  Calendar): "Recognise times in tasks" / "Type 'pay rent friday' and the task
  gets that day. Off: the words stay plain." Add all 14 language files and
  regenerate `keys.txt`.
- Docs: README Todo section and CLAUDE (note the switch can turn it off).

Steps:
- [ ] 12.0 Confirm the Settings page (Tabs recommended vs Calendar) and row
      wording; confirm off means no date extraction and plain text.
- [ ] 12.1 Add `[todo] auto_time`, pure parse gating and unit tests.
- [ ] 12.2 Panel preview/add path + Settings switch + 14-language strings.
- [ ] 12.3 Verify on/off with dates, old config round-trip, docs.

Acceptance: with the switch off a typed task with time words is stored with
its text and no due date (and no date hint); with it on the old automatic
dates return; the choice persists across restart and backup.
## Other user-facing issues found (read-only review; not scheduled yet)

- [ ] Settings sidebar clipping at minimum height (covered by 1.5 once task 1
      starts).
- [ ] Settings has no keyboard operation at all beyond the new search field
      (`ACCESSIBILITY.md:25`).
- [ ] Screen readers (Narrator/NVDA) can't read PixelPerch's self-drawn
      controls, and Windows contrast themes don't change its colours
      (`ACCESSIBILITY.md:23`, `:27`).
- [ ] Apps running as administrator get no tray icons on PixelPerch's dock,
      and their windows can't be closed or ended from it.
- [ ] Adding an AI app in Settings only works from the clipboard ("Paste
      link"); there is no field to type a website or program path.
- [ ] ACCESSIBILITY.md lists 12 languages while README says 14 (misses
      Traditional Chinese and Hebrew); docs mismatch.
- [ ] Windows 10 and ARM64 have limited/zero real-PC coverage; mixed-DPI
      multi-screen layouts are logic-tested only.
- [ ] Unverified in `CLAUDE.md` "Not proven yet": Store self-update, #304
      click-past-Start with a real game, #313/#312 fallback with real
      cleaners/Controlled folder access, portable "Set up" (#253), and one
      user's unexplained idle 5% CPU.
- [ ] Setup is unsigned (Windows warning, Smart App Control may block it) and
      notifications need a one-time certificate trust by an administrator.
- [ ] Music limits: only players shown in Windows media controls appear; some
      players lack seek or length; helper-played sound (Spotifast) moves the
      main volume instead of the player's.
- [ ] Document conversion needs Microsoft Office or LibreOffice; passworded
      files and videos Windows can't play can't be converted.
- [ ] Data limits: 300 todos, 200 clipboard items/200 MB of pictures; the
      backup leaves out clipboard history, screen time and calendar links;
      notes have no password.

## 1.4.2 隐私与数据保护复核

- [x] 核对上游版本、安装流程、本地保存及对外请求。基线为上游
      `v1.4.2`（`43b836d`）及本地 `1532c18`。程序源码相同。
      GitHub 安装包与安装后的程序相差一个包名，见 `src/setup/identity.rs:56-69`。
- [x] 复核下列行为。未勾选项是改进建议，尚未排期或修复。
      “逻辑已测”表示用虚构数据单独运行了相关 Rust 函数。
      其他判断来自代码审阅，均未在真实历史记录上试删或试贴。

### 优先处理

- [ ] P1 让安装位置与个人数据权限相匹配。GitHub 版将数据写在程序旁，
      普通剪贴板、笔记等可以明文读取。选择多人可写目录时应提示风险。
      用两个标准账户验证个人数据和自启程序的访问范围。
      见 `src/config/mod.rs:1138`、`src/kept.rs:19`、`src/autostart.rs:24`。
- [ ] P2 分开处理保密复制和普通复制。当前默认保留来源标为私密的复制，
      识别依赖来源标记，未标记的敏感文字会按普通文本保存。
      密码卡提示“复制”，单击还可能向前台窗口粘贴。建议默认跳过私密内容，
      保密卡只复制，明确普通文本和图片的保存范围。识别及粘贴条件逻辑已测。
      见 `src/config/mod.rs:469`、`src/clipboard/watch.rs:34`、
      `src/clipboard/store.rs:145`、`src/clipboard/panel.rs:380,508`。
- [ ] P3 说明“暂停刘海”时仍在运行的服务，提供真正暂停记录的入口。
      目前隐藏灵动岛后仍分发剪贴板事件，屏幕时间也独立计数。
      剪贴板自己的暂停状态在面板重建时重置。
      见 `src/app.rs:2108,2696`、`src/clipboard/panel.rs:156,560-575`、
      `src/screentime/watch.rs:439`。
- [ ] P4 区分通知显示、读取与系统授权。保留通知标签且有系统授权时，
      关闭“显示通知”只拦截面板更新，监听器仍可读取标题和正文，
      任务栏也会先收到事件。关闭后应明确是否停止读取并处理旧列表。
      见 `src/notifications/panel.rs:187,536`、`src/notifications/listener.rs:139,281`、
      `src/app.rs:1876`、`src/taskbar/mod.rs:541`。
- [ ] P5 冷启动配置损坏时避免恢复采集。解析失败会回到默认剪贴板设置和
      空的排除列表，屏幕时间保留值回退到两年。应提示并保留上次有效的
      隐私选择，无法确认时暂停采集。用损坏的测试配置与热重载对照。
      见 `src/app.rs:3166`、`src/main.rs:121-137`、`src/config/mod.rs:469`。

### 补充说明与清理范围

- [ ] P6 更新隐私说明。屏幕时间还会存程序路径，按天汇总前后台毫秒数。
      启用同步歌词后精确查询还会传专辑与时长。通知安装步骤应说明将
      证书添加到本机 TrustedPeople 的用途。见 `src/screentime/mod.rs:68-86`、
      `src/music/lyrics.rs:161`、`src/setup/identity.rs:82`、`src/setup/window.rs:406`。
- [ ] P7 删除自定义 AI 入口时一并清理排序记录。拖过顺序后移除网站，
      完整目标地址仍可能留在 `ai.order` 并进入设置备份。排序保留逻辑已测。
      用虚构网址验证移除后配置与新导出都不再包含该地址。
      见 `src/ai/mod.rs:67,107`、`src/ai/panel.rs:383`、
      `src/settings/window.rs:794`、`src/backup.rs:124`。
- [ ] P8 卸载时给出实际删除范围。默认保留数据，勾选后删除整个
      `data`，包括笔记、待办、提醒和恢复副本。Windows 截图目录里的图片
      仍在。建议列出受影响的内容并提供导出入口。
      见 `src/setup/window.rs:78,412`、`src/setup/install.rs:348`、
      `src/tools/capture.rs:161-196`。

## 1.4.2 新增体验问题

- [x] 对照上方用户清单与已知限制去重。以下按影响排序，均为待评估项。
      文中路径从 `src/` 起算。手动验证删除、清空等操作时只用测试数据。

### 容易误操作或丢失数据

- [ ] U01 通知页点击卡片会尝试切到来源应用，随后立即移除系统通知。
      缺少应用标识或启动失败时也会移除。应在失败时保留原通知，
      并区分“打开应用”和“打开具体消息”。
      见 `notifications/panel.rs:285`、`search/running.rs:175`、`notifications/listener.rs:197`。
- [ ] U02 通知页二次确认“全部清除”后会清空 Windows 通知中心，
      包括尚未同步到面板的通知。“勿扰”也作用于 Windows。
      确认时应标出范围，或只清除本次选中的记录。
      见 `notifications/panel.rs:330,493,507`、`notifications/listener.rs:205,251`。
- [ ] U03 剪贴板点一次“排除应用”会删除该来源全部未固定历史和关联图片，
      排除配置保存失败也照删。将“以后不记录”和“清除已有内容”分开，
      显示条数并在保存失败时保留历史。见 `clipboard/panel.rs:434,517-535`。
- [ ] U04 保留上限可设 500，创建面板时却先按 200 裁剪。
      350 条未固定记录裁剪后再调到 500 仅剩 200 条，逻辑已测。
      应在加载前应用配置，验证重启和重开标签后数量不变。
      见 `settings/model.rs:676`、`clipboard/panel.rs:147,570`、`clipboard/store.rs:152`。
- [ ] U05 下调剪贴板上限会等到下次剪贴板变化才裁剪，返回的图片列表
      没有被处理。此后清空未固定记录也找不到这些图片，可能残留 PNG。
      裁剪及清空返回值逻辑已测。应在索引保存成功后清理相应图片。
      见 `clipboard/panel.rs:186,548,570`、`clipboard/store.rs:70,100,117`。
- [ ] U06 待办和提醒在写盘失败时仍清空输入，文件架也可能只在内存里更新。
      对只读测试目录验证可见报错、保留输入和重试。
      见 `todo/panel.rs:77,253`、`calendar/remind.rs:81,123`、
      `calendar/panel.rs:132`、`shelf/panel.rs:118`。
- [ ] U07 待办点击文字会直接切换完成状态。单条删除、清除已完成、
      清空文件架都没有撤销。建议分开编辑和勾选，并提供短时撤销。
      文件架清空仅移除条目，原文件仍在。见 `todo/panel.rs:151,228`、`shelf/panel.rs:343`。
- [ ] U08 待办与日历输入框粘贴超过 64 个字符时无提示截断，
      末尾时间可能丢失。粘贴逻辑已测。应提示超长并保留完整原文供修改。
      见 `ui/field.rs:14,86,170`、`todo/panel.rs:49`、`calendar/panel.rs:116`。

### 操作反馈与功能联动

- [ ] U09 关闭 Dock 和托盘图标后暂停灵动岛，常用恢复入口都隐藏，
      开岛快捷键也忽略暂停状态下的操作。再次手动启动程序可恢复并打开设置。
      快捷键和重开判断逻辑已测。暂停期间应保留一个可见入口。
      见 `app.rs:610,2108,2511`、`presence.rs:90`、`launch.rs:65`。
- [ ] U10 在 Windows 清掉通知，岛上列表会移除对应项，未读数仍可能大于零。
      列表同步与计数逻辑已测。应按仍存在的未读 ID 计数，
      打开通知页前也要同步。见 `notifications/panel.rs:120,274,405`、`notifications/store.rs:63`。
- [ ] U11 关闭日历标签会停止本地提醒计时，已启动的订阅线程在本次运行中
      仍可能刷新。隐藏工具或搜索也会停用对应快捷键。设置中应显示这些影响。
      见 `app.rs:616,851,2084`、`calendar/remind.rs:150`、`calendar/feeds.rs:139,183`。
- [ ] U12 启动 5 分钟计时，一分钟后关掉并重开小组件标签，再启动 25 分钟。
      两次计时可能得到相同编号，旧到期事件可让新计时提前 21 分钟结束。
      编号及结束判断逻辑已测。应区分面板实例并忽略过期事件。
      见 `widgets/timer.rs:34,52,84`、`widgets/panel.rs:189,449,489`。
- [ ] U13 同版本两次启动探测亮度失败后，后续会跳过该显示器的 DDC/CI。
      跳过与换版本重试逻辑已测。应解释跳过原因，保留防黑屏措施，
      允许用户主动重试。见 `controls/display.rs:461,514,636`。
- [ ] U14 工具页“屏幕”截取灵动岛所在屏，选区时按 Enter 则会截取所有屏幕。
      工具页还会展示系统截图目录中的近期 PNG。应写明截图范围和预览来源，
      并允许隐藏预览。见 `app.rs:912`、`tools/picker.rs:84,153`、
      `tools/capture.rs:62,226`、`tools/panel.rs:335,357`。
- [ ] U15 启用 Dock 并将电池按钮设为打开 Windows 时，快捷控制标签会被过滤，
      即使电池图标本身已隐藏。应解释联动或允许独立选择。
      见 `app.rs:599`、`settings/model.rs:499-510`。

### 复核方法

- [x] 用虚构数据独立编译源文件中的纯逻辑，核对 11 个案例。
      包括复制标志、粘贴目标、历史上限、图片裁剪、未读数、横幅策略、
      长文本、暂停与重开、计时器、亮度探测和 AI 排序。
      这些检查验证当前行为，不代表上述问题已修复。未运行整套应用测试，
      未在用户桌面操作系统通知、截图或设备开关。

## Working rules

- One small logical change per commit; update this file in the same commit.
- Never commit user-owned changes. The clone tree was clean at `c466f14`.
- Run `cargo test --quiet` after a feature step, and once more for the whole
  delivery; record failures honestly.
- Do not change the project's light/privacy tradeoffs without writing them
  down in `CLAUDE.md` and the README's "What goes online".
- Temp files made for a step get cleaned before its commit.