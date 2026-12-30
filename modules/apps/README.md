# 桌面应用模块

`modules/apps` 是一组 NixOS 桌面应用模块。每个应用目录维护 NixOS 模块入口、上游安装包和沙箱策略；公共实现位于 [lib/](./lib/)。本 README 依据当前源码说明模块选项、默认权限、打包方式和维护流程。

## 应用目录

[default.nix](./default.nix) 会自动导入 `modules/apps/` 下所有带 `default.nix` 的子目录，并导入该目录下的独立 `.nix` 文件；`lib/` 不作为应用导入。因此新增应用通常不需要修改聚合文件。

| 模块 ID | 应用 | 启动别名 | 备注 |
| --- | --- | --- | --- |
| `chatgpt` | ChatGPT Desktop | — | 独立的私有 Nix Store 和开发 Shell；图形入口和 Shell 均含 QEMU/KVM 与容器运行权限；详见 [专用说明](./chatgpt/README.md)。 |
| `clash-verge` | Clash Verge Rev | — | WebKit 应用。 |
| `firefox` | Firefox | — | 支持 `http`、`https`、`ftp` URI。 |
| `firefox-developer-edition` | Firefox Developer Edition | `firefox-devedition` | 默认使用原生 Wayland text-input-v3 输入法前端；支持 `http`、`https` URI。 |
| `microsoft-edge` | Microsoft Edge 稳定版 | `edge`、`microsoft-edge-stable` | Electron 应用。 |
| `microsoft-edge-dev` | Microsoft Edge Dev | `edge-dev` | Electron 应用。 |
| `onlyoffice` | ONLYOFFICE Desktop Editors | `onlyoffice-desktopeditors`、`desktopeditors` | Qt 5 应用。 |
| `peazip` | PeaZip | `PeaZip` | Qt 6 应用；可配置 7-Zip 引擎。 |
| `qq` | Linux QQ | `linuxqq` | 支持 x86_64 与 aarch64 安装包。 |
| `steam` | Steam | `steam-run`、`steam-shell` | Steam GUI 与 `steam-run` 是独立沙箱入口；`steam-shell` 复用 `steam-run` 计划；游戏入口默认关闭。 |
| `telegram-desktop` | Telegram Desktop | `telegram` | 支持 `tg` URI。 |
| `v2rayn` | v2rayN | — | .NET 桌面应用。 |
| `vscode` | Visual Studio Code | `code` | Electron 应用。 |
| `vscode-insiders` | Visual Studio Code Insiders | `code-insiders`、`vscode-insider`、`code-insider` | Electron 应用。 |
| `wechat` | 微信 Universal | `wechat-universal`、`weixin` | 固定的 x86_64 包内嵌 Qt 5；支持 x86_64 与 aarch64 安装包。 |
| `wine` | Wine 通用 Windows 兼容环境 | `wine-sandboxed`、`wine-box`、`wine-shell` | Wine 容器入口，不绑定某一个 Windows 程序。 |

启用应用：

~~~nix
{
  desktop.apps.firefox.enable = true;
  desktop.apps.vscode.enable = true;
}
~~~

别名作为命令和模块启用项提供。例如 `desktop.apps.code.enable = true;` 会安装 VS Code 的 `code` 启动命令。单独启用 `desktop.apps."steam-run".enable` 会安装 `steam-run` 命令，但不启用 Steam GUI 桌面入口；`steam-shell` 在同一个 `steam-run` managed sandbox 中运行 Bash，参数原样传给 Bash，不带参数且连接终端时进入交互式 Bash。Steam GUI 与 `steam-run` 使用相同的沙箱权限，状态域和重复打开策略仍各自独立；Steam FHS 的 `steam` 命令可从 shell 中调用。

Steam GUI 和 `steam-run` 都通过 `GBM_BACKENDS_PATH` 告知 pressure-vessel 去 `/usr/lib64/gbm` 和 `/usr/lib32/gbm` 查找 Mesa 后端。SteamRT3 的启动服务和客户端都连接同一个会话总线代理。上游代理按 listener 和 backend 登记已完成 D-Bus `Hello` 的 peer；Steam 的精确 `inbound.peer` 规则允许它们向 `LaunchAlongsideSteam` 发送 `Launch`、`SendSignal`，并接收 `ProcessExited` 单播。可用 [总线探针](../../tests/bus-activation-probe.py) 验证双向通信和宿主调用隔离。

启用 Wine 会同时安装 `wine-shell`。它在独立沙箱中启动 Bash，与 `wine` 共享 HOME、Wine 前缀和盘符映射，沿用 `desktop.apps.wine.entries.app` 的权限和文件授权。可在终端直接运行 `wine-shell`，也可用 `wine-shell -c 'wine --version'` 执行命令。Bash 参数中的路径按沙箱内路径解释。

## 沙箱权限策略

公共策略编译器 [lib/policy.nix](./lib/policy.nix) 定义权限维度和校验逻辑；每个应用目录下的 `policy.nix` 声明入口、必需权限、可选权限、文件用途和状态目录。NixOS 选项由 [mk-app-module.nix](./lib/mk-app-module.nix) 暴露为 `desktop.apps.<模块 ID>.entries.<入口>`。

普通应用启用时，其主入口使用策略声明的必需权限；`optIn = true` 的入口默认关闭。可选权限默认关闭；基础配置可通过 `config/apps/default.nix` 用 `lib.mkDefault` 为常用功能选择默认值，主机配置仍可覆盖。入口选项的值是策略列出的单个值，例如 `network = "host"`，不是列表。

### 权限值

| 选项 | 值 | 沙箱效果 |
| --- | --- | --- |
| `network` | `host` | 共享宿主网络命名空间，可访问本机网络服务。未授予时入口使用隔离网络。 |
| `display` | `wayland`、`wayland-x11`、`x11` | 只挂载所选显示协议需要的本地 socket；`wayland-x11` 同时提供 Wayland 与 XWayland 连接，应用仍使用原生 Wayland 界面。X11 共享显示本身有跨窗口访问风险。 |
| `audio` | `pulse` | 连接当前用户的 PulseAudio/PipeWire Pulse socket。 |
| `route` | `bypass` | 通过 `proxy-bypass` 组运行，用于绕过透明代理路由；需同时有 `network = "host"` 和已启用的 `services.socks-tun`。 |
| `graphics` | `render` | 挂载渲染设备、宿主 Mesa 驱动，以及对应 GPU 的只读 sysfs 设备信息。不会开放 DRM 主设备或其他 GPU 的 sysfs 树。 |
| `fonts` | `system` | 将 NixOS `fonts.packages` 中的系统字体包加入应用闭包、Fontconfig 配置和 FHS 字体目录；不挂载宿主字体目录或用户 HOME 字体目录。 |
| `drivers32` | `enabled` | 挂载 32 位 Mesa 驱动。 |
| `nested` | `user` | 允许沙箱进程再创建用户命名空间，供 Chromium、容器等使用。 |
| `portal` | `desktop` | 通过 D-Bus 代理开放 Settings `Read`、`ReadOne`、`ReadAll`、`SettingChanged` 和 Portal `Properties.Get`，用于读取桌面配色并接收动态切换。 |
| `xdgOpen` | `host` | 通过 XDG Desktop Portal 调用宿主默认程序；URL 使用 `OpenURI`，本地文件以文件描述符交给 `OpenFile`。 |
| `notifications` | `notify` | 通过 D-Bus 代理开放通知发送方法。 |
| `tray` | `status-notifier` | 通过过滤后的用户会话 D-Bus 代理注册 StatusNotifierItem。公共策略统一开放两个精确 watcher 名称，并允许应用以 PID-ID 形式拥有 `org.kde.StatusNotifierItem` 或 `org.freedesktop.StatusNotifierItem` 名称；代理核对名称 PID 与 owner PID。托盘宿主可从任意会话总线唯一名称调用当前应用 unique name 或经 PID 校验的 item 名称上的标准 StatusNotifierItem、DBusMenu、只读 Properties 和 Introspect 方法。应用发出的托盘更新信号仅在名称属于当前应用连接且接口、成员符合标准托盘更新列表时放行；名称可为当前应用 unique name 或经 PID 校验的 PID-ID item 名称。 |
| `inputMethod` | `fcitx`、`ibus`、`fcitx-ibus`、`fcitx-xim`、`wayland-text-v3` | `fcitx` 始终加入 GTK 客户端模块；Qt 5 / Qt 6 应用只加入匹配主版本的 Fcitx Qt 模块，并设置对应版本的 `QT_PLUGIN_PATH`；非 Qt 应用不加入 Qt Fcitx 模块，也不设置 `QT_PLUGIN_PATH`。`ibus` 加入 IBus 客户端；`fcitx-ibus` 加入 GTK Fcitx 和 IBus 客户端，GTK 使用 Fcitx，Qt 使用 IBus；`fcitx-xim` 不开放输入法 D-Bus 接口、不设置 `QT_IM_MODULE`，改用 GTK 的 XIM 模块和 `XMODIFIERS`，并提供 Fcitx XIM 要求的 UTF-8 `LC_CTYPE`；`wayland-text-v3` 设置 `QT_IM_MODULE=text-input-unstable-v3`，由应用通过 Wayland 原生协议接入输入法，不注入 GTK/X11 输入法模块。 |
| `seccomp` | `development` | 加载开发工具使用的 seccomp 规则。 |
| `cgroup` | `read` | 只读挂载 cgroup 信息。 |
| `kvm` | `device` | 挂载 `/dev/kvm`。 |
| `tun` | `device` | 挂载 `/dev/net/tun`。 |
| `gamepad` | `joystick` | 仅挂载配置并校验过的单个游戏手柄。 |

**路由与文件选择器的组合限制：** `route = "bypass"` 通过 `sg proxy-bypass` 改变进程的 GID；宿主的 XDG Document Portal 是未启用 `allow_other` 的 FUSE 文件系统，要求调用者的 UID/GID 与挂载者一致。两者不能同时使用，策略编译器会拒绝该组合。基础配置在 v2rayN 和 Clash Verge 启用 bypass 时不默认开启 FileChooser；关闭入口的 bypass 后，原有 FileChooser 默认值自动恢复。Portal Settings、托盘、宿主 URI 打开、显式 grant 以及 `--app-import` 不受此限制。不要通过开放 FUSE 的 `allow_other` 或取消代理路由来绕过此限制。

应用专属的 D-Bus 规则在对应的 `policy.nix` 文件中声明为 `entries.<entry>.bus`：客户端方法使用 `client_calls`，客户端广播信号使用 `client_broadcast_signals`，后端广播信号使用 `backend_broadcast_signals`；入站方法和定向信号分别放在 `inbound.backend.method_calls` / `unicast_signals` 或 `inbound.peer.method_calls` / `unicast_signals`。公共策略编译器会把这些规则与 Portal、FileChooser、托盘等通用权限生成的规则合并。两组激活规则各自默认空数组并独立去重。每条规则以 `exact` 或 `namespace` 匹配 well-known 名称，`backend` 仅允许 `session`，省略时自动补齐。peer 规则只在同一 listener 和 backend 内、双方都已完成 D-Bus Hello 的连接之间匹配；配置了 `signature` 时会要求消息签名完全相同。显式启动始终要求 start，无 owner 的普通调用同时要求 start 和方法授权。枚举只看 list，现有入口均不允许枚举；入口设置不能覆盖应用策略里的规则。

### 各应用入口的默认策略

下表中“必需”由模块策略固定；“可选”只有显式设置后才开放。文件用途还需通过下面的 `grants` 或一次性导入/导出流程授权。

| 模块 ID / 入口 | 默认必需权限 | 可选权限及文件用途 |
| --- | --- | --- |
| `chatgpt.app`、`chatgpt.shell` | Wayland、宿主网络、嵌套用户命名空间、渲染设备、开发 seccomp、KVM、只读 cgroup、TUN | 默认选择 Portal、FileChooser、系统字体、宿主 URI 打开、通知、StatusNotifier 托盘、Fcitx；`files.project`：目录，ro/rw；`files.shared`：只读目录 |
| `clash-verge.app` | Wayland、宿主网络 | 默认选择 StatusNotifier 托盘；GPU 渲染；`route = "bypass"`；`files.import`：只读文件 |
| `firefox.app` | Wayland、宿主网络、Pulse 音频、嵌套用户命名空间 | 默认选择 GPU 渲染、通知、GTK Fcitx 模块；`files.download`：rw 目录，`files.shared`：ro 目录 |
| `firefox-developer-edition.app` | Wayland、宿主网络、Pulse 音频、嵌套用户命名空间 | 默认选择 GPU 渲染、通知、Wayland text-input-v3；也可选 GTK Fcitx 模块；`files.download`：rw 目录，`files.shared`：ro 目录 |
| `microsoft-edge.app`、`microsoft-edge-dev.app` | Wayland、宿主网络、Pulse 音频、嵌套用户命名空间 | 默认选择 GPU 渲染、通知、Fcitx；`files.download`：rw 目录，`files.shared`：ro 目录 |
| `onlyoffice.app` | X11 | 默认选择 GPU 渲染与 Fcitx XIM；`files.import`：只读文件；`files.work`：ro/rw 目录 |
| `peazip.app` | X11 | GPU 渲染；可选 Fcitx、IBus 或 XIM 输入法；`files.import`：只读文件；`files.output`：rw 目录 |
| `qq.app` | Wayland + XWayland、宿主网络、嵌套用户命名空间 | 默认选择 GPU 渲染、通知、StatusNotifier 托盘、Wayland text-input-v3；Pulse 音频；X11 `CLIPBOARD` 由应用专用 Rust preload bridge 接入 Wayland data-control；`files.import`：只读文件；`files.export`：rw 目录；`files.download`：rw 目录；`files.shared`：ro 目录 |
| `steam.app`、`steam.steam-run`（`steam-run` opt-in；`steam-shell` 也使用此计划） | X11、宿主网络、Pulse 音频、嵌套用户命名空间、渲染设备、32 位驱动 | 默认选择 Portal、FileChooser、系统字体、宿主 URI 打开和 StatusNotifier 托盘；游戏手柄；`files.library`：rw 目录，默认映射到 `~/Games` |
| `telegram-desktop.app` | Wayland、宿主网络 | 默认选择 GPU 渲染、通知、StatusNotifier 托盘、Fcitx；Pulse 音频；`files.import`：只读文件；`files.export`：rw 目录；`files.download`：rw 目录；`files.shared`：ro 目录 |
| `v2rayn.app` | X11、宿主网络 | 默认选择 StatusNotifier 托盘；GPU 渲染；`route = "bypass"`；`files.import`：只读文件 |
| `vscode.app`、`vscode-insiders.app` | Wayland、嵌套用户命名空间 | 默认选择宿主网络、GPU 渲染、Fcitx；`files.project`：ro/rw 目录 |
| `wechat.app` | Wayland、宿主网络 | 默认选择 GPU 渲染、通知、StatusNotifier 托盘、Wayland text-input-v3 输入法；Pulse 音频；`files.import`：只读文件；`files.export`：rw 目录；`files.download`：rw 目录；`files.shared`：ro 目录 |
| `wine.app`、`wine.shell` | X11、Pulse 音频 | 默认选择宿主网络、GPU 渲染、Portal、FileChooser、系统字体和宿主 URI 打开；用户会话启动 XEmbed 到 StatusNotifier 桥接服务；`files.import`：只读文件；`files.download`、`files.games`：ro/rw 目录；`files.games` 默认映射到 `~/Games`，即 Wine `E:` 盘 |

### 重复打开策略

每个入口在 `policy.nix` 中显式声明 `repeatOpen.strategy`，没有根据显示权限推导的默认值，也不提供用户级覆盖选项。

| 策略 | 入口 |
| --- | --- |
| `reuse-sandbox` | Firefox、Firefox Developer Edition、Edge、Edge Dev、VS Code、VS Code Insiders、QQ、微信、Steam GUI、ONLYOFFICE、PeaZip、Telegram Desktop |
| `activate-window` | Clash Verge（`clash-verge`、`clash-verge-rev`）、ChatGPT（`chatgpt`）、v2rayN（`v2rayn`、`v2rayN`） |
| `independent` | Wine、ChatGPT shell、Steam `steam-run`（包括 `steam-shell`） |

`reuse-sandbox` 只复用同一运行计划身份的 runner 和沙箱。应用闭包、权限或挂载计划变化会产生新 key；桌面启动器和命令别名使用同一 key。后续 URI、文件和命令参数会发给同构建的沙箱处理。运行中的 runner 持有应用闭包、Nix runner 和启动 wrapper 的 GC roots；主实例退出后清理。系统包提供当前 entry 的 key，旧 wrapper 转发到旧构建时会在成功后向 stderr 提示。

`activate-window` 仅对无参数调用查询 Niri。launcher 从入口声明的精确 `app_id` 中选择窗口，优先当前聚焦窗口，再按 `focus_timestamp` 最近者和窗口 ID 排序；聚焦后会验证目标仍存在且已聚焦。查找失败、Niri 不可用或无匹配窗口时启动独立沙箱。URI、文件或其它参数总是启动独立沙箱，确保打开请求不会被丢弃。并发启动通过短期 host lock 协调。

`independent` 每次调用都启动新沙箱。计划 schema 为 v11；v10 及更早版本 manifest 和缺少 `repeatOpen` 的计划会被拒绝。

启用应用时，`config/apps/default.nix` 会为对应入口选择默认权限；这些默认使用 `lib.mkDefault`，可由主机配置覆盖为 `null`。ChatGPT 的 `app` 和 `shell` 使用相同的默认权限；Steam 的 `steam-run` 与 Steam GUI 使用相同权限。Settings `Read` / `ReadOne` / `ReadAll` 和广播 `SettingChanged` 都由 Portal 权限单独控制；Portal 权限或 FileChooser 权限任一启用时才开放精确 Portal 对象上的 `Properties.Get`。客户端可通过这些方法读取 `org.freedesktop.appearance/color-scheme` 并接收配色变更。Portal 路由由宿主 Niri 会话配置；图形会话启动时会预启动 `xdg-desktop-portal`，服务环境设置 `XDG_CURRENT_DESKTOP=niri`，启用 darkman Settings 后端时门户服务排在 darkman 之后。

字体以只读 Nix store 闭包提供，应用使用独立生成的 Fontconfig 配置，并加载 NixOS `fonts.fontconfig.confPackages` 中的渲染与字体规则；ONLYOFFICE 还会获得一份解引用后的字体树，适配其内部扫描器。配置不会把宿主字体目录或用户 HOME 字体目录挂进沙箱。ChatGPT、Telegram Desktop、Firefox、Microsoft Edge 和 Edge Dev 默认选择通知与 Fcitx 输入法权限；QQ、Firefox Developer Edition 和微信默认使用原生 Wayland text-input-v3，避免向这些 Wayland 输入路径注入 GTK/X11 输入法模块。ChatGPT、QQ、微信、Steam、Telegram Desktop、Clash Verge 和 v2rayN 默认选择 StatusNotifier 托盘权限。托盘的 watcher、PID-ID item 所有权校验、宿主回调及应用状态信号由公共策略按标准 StatusNotifierItem 与 DBusMenu 协议统一生成；无需按应用枚举托盘宿主名称。托盘权限只在用户会话 D-Bus 代理上开放两个精确 watcher 名称，并允许 `org.kde.StatusNotifierItem` 与 `org.freedesktop.StatusNotifierItem` 的 PID-ID 形式；不开放整个 `org.kde.*` 或 `org.freedesktop.*` 名称空间。QQ clipboard bridge 优先使用 `ext-data-control-v1`，其次使用 wlr data-control；合成器未提供这两种协议时按原 X11 selection 路径回退。单次传输限制为 32 MiB；当前不支持 X11 INCR selection transfer。Wine 使用旧式 XEmbed 托盘协议；启用 Wine 时，用户会话服务 `wine-sni-bridge` 在宿主 X11 显示上接收图标并注册为 StatusNotifierItem。Niri 自启动会把 X11 显示环境导入用户 systemd 管理器后启动该服务，并隐藏服务自身的辅助窗口。GPU 权限会挂载 `/dev/dri/renderD128`、`/run/opengl-driver`，并在私有 `/sys` 中只呈现该 DRM 节点对应 GPU 的只读设备树及 PCI 设备项；不会暴露其他 PCI 设备、整个宿主 `/sys` 或 `/dev/dri/card*`。ChatGPT 的 `shell` 随主应用提供；两个入口均提供 QEMU/KVM 与 rootless 容器权限。Steam GUI 的策略可随 `desktop.apps.steam.enable` 开启，`steam-run` 仍是另一个 opt-in 入口。

图形 `app` 入口默认还选择独立的 `fileChooser = "desktop"` 能力。它允许精确 Portal 对象上的 `Properties.Get`（供客户端读取 FileChooser 版本；代理无法按请求参数限制属性名）、FileChooser `OpenFile` / `SaveFile`、Request `Close` 和发往当前应用的单播 Request `Response`，并把当前用户的 `${XDG_RUNTIME_DIR}/doc` 以读写方式挂入沙箱；实际文件访问仍由 Document Portal 按文档授权。Settings Portal 与 FileChooser 的 D-Bus 方法仍各自受自己的能力控制。GTK/GIO 会收到 `GTK_USE_PORTAL=1` 和 `GIO_USE_PORTALS=1`；这不会强制 Qt、Electron 或应用自带对话框改用 Portal。关闭某个入口的 `fileManager` 不会改变 `fileChooser`。

托管 FileChooser 由 [独立 daemon](../portal/termfilechooser/daemon) 使用 `termfilechooser-rs` 的公开接口按动态 `app_id` 路由。daemon 通过上游 `Daemon::run_with_pipeline_factory` 接收已初始化的宿主 pipeline，再包装 managed 请求处理逻辑；上游源码保持原样，普通应用仍交给上游宿主执行器。FileChooser 开启时，即使入口将 `fileManager` 设为 `null`，应用计划也会挂载 `/run/app-bin/yazi`、终端 `/run/app-bin/terminal`、chooser launcher、`/run/yazi` 和相应配置。`app-launcher-scope` 为每次启动生成独立 128 位 session ID 和 unit nonce，在宿主 `XDG_DATA_HOME/applications` 原子发布临时 desktop 文件，再将 `app-launcher` 放进 `app-dotbase-<portal_app_id>-u<nonce>.scope`；XDP 从调用 PID 的 systemd unit 找到该 desktop identity，并将完整动态 ID 交给 Rust hybrid pipeline。pipeline 只把已注册的 managed ID 交给当前应用 runner；未知 session、entry 不匹配或授权失败都会拒绝，不会启动宿主 chooser。runner 在原 Bubblewrap namespace 中启动终端和 Yazi PTY，不会另建沙箱。

Nix 生成的受信 registry 保存 app/entry、sandbox HOME 和 grant 映射。managed chooser 用目录 FD、no-follow 和 mount ID 校验选中对象，并检查文件类型、grant mode 和结果数量；通过检查后，Portal response 保留调用方 namespace 路径。未注册的普通桌面应用走上游 host pipeline 和 Yazi host executor。host adapter 使用上游 NUL 结果协议；由于 Yazi 当前按行写结果，含换行的文件名会被拒绝。`open-multiple-directories` 不在默认 routes 中。`--app-import` / `--app-export` 仍通过宿主 chooser 完成，不进入 Portal managed route。

### 托管应用输出日志

每个托管入口默认把 Rust 运行时 JSON Lines 事件、无 TTY 时的应用 stdout/stderr 和 `APP_LAUNCHER_TIMING=1` 记录写入 `~/.local/state/managed-apps/<应用 ID>/<入口名>.log`。运行时事件包含 schema 版本、时间戳、级别、target、组件、PID、消息及可选入口上下文；无 TTY 时应用原始输出仍按原样记录和转发，不解析为事件。交互 TTY 的专用 PTY 只转发终端字节，不把 ANSI 屏幕绘制序列写入日志；Rust 结构化运行时事件仍正常落盘。单个日志文件有字节上限，超过时会原子截去较旧内容并留下截断标记，并一次留出追加空间，避免持续输出时逐块重写接近上限的文件。日志目录使用 0700 权限，日志及锁文件使用 0600 权限；启动器会拒绝符号链接、错误 owner 和非普通文件。日志目录位于应用沙箱外，不会作为权限或挂载提供给应用。

默认上限是 16 MiB，可设置主机默认值，并按入口覆盖或关闭：

~~~nix
desktop.appPolicy.logging.maxBytes = 32 * 1024 * 1024;
desktop.appPolicy.logging.level = "info";
desktop.appPolicy.logging.format = "json";

desktop.apps.firefox.entries.app.logging = {
  enable = true;
  maxBytes = 8 * 1024 * 1024;
  level = "debug";
  format = "text";
};

desktop.apps.chatgpt.entries.shell.logging.enable = false;
~~~

`maxBytes = null`、`level = null` 和 `format = null` 时分别继承主机策略值。级别可选 `trace`、`debug`、`info`、`warn`、`error` 或 `off`；格式可选 `json` 或 `text`。上限有效范围为 4 KiB 到 1 GiB，必须是整数。关闭文件日志后，Rust 事件仍写到 stderr，应用 stdio 保持原行为。无 TTY 时启动器直接转发并记录 stdout/stderr；连接交互终端时，无论日志开关如何，都会通过专用 PTY 独立转发输入和输出，并为沙箱进程建立 controlling TTY。PTY 原始输出不会落盘。Rust helper 在沙箱内读取保留环境变量 `MANAGED_APP_LOG_LEVEL` 和 `MANAGED_APP_LOG_FORMAT`；直接运行时默认使用 `info` / `json`。

### 授予可选权限和文件路径

例如，给 VS Code 开放网络并授权一个项目目录：

~~~nix
desktop.apps.vscode = {
  enable = true;
  entries.app.network = "host";
  entries.app.grants.repo = {
    purpose = "project";
    mode = "rw";
    source.home = "Projects/demo";
    reason = "编辑 demo 项目";
  };
};
~~~

目录默认以 `/grants/repo` 出现在沙箱内。`source.home` 是相对于用户 HOME 的路径。单个文件也可授权，但目的和模式必须符合该应用 `policy.nix` 所列的文件用途；例如 `import` 只允许 `ro`，目录用途则可允许 `ro` 或 `rw`。源路径组件不能是符号链接；目录树可含符号链接，但不能含特殊文件或嵌套挂载。符号链接在沙箱命名空间内解析，不会跟随宿主路径。每个入口中互相重叠的授权路径会被拒绝。

授权也可显式指定 HOME 内的挂载目标，适合应用默认目录：

~~~nix
desktop.apps.firefox.entries.app.grants.downloads = {
  purpose = "download";
  mode = "rw";
  source.home = "Downloads";
  target.home = "Downloads";
  reason = "将下载保存到指定目录";
};
~~~

未指定 `target.home` 时仍挂载到 `/grants/<名称>`。HOME 目标必须是安全的相对路径，且不能与同一入口的其他授权目标重叠。带有 `download` 用途的 HOME 目标还会设置 `XDG_DOWNLOAD_DIR`。

多个应用需要访问同一目录时，可为 grant 设置相同的 `share` 标识。系统只允许来源路径完全相同、访问模式相同、均为目录且标识完全相同的授权重叠；其他跨状态域重叠仍会被拒绝。共享目录可只读用于上传或发送文件，接收文件应保存到独立下载目录。

若希望访问独立目录，可注册一个绝对根路径，再通过相对路径引用：

~~~nix
desktop.appPolicy = {
  roots.projects = "/srv/projects";
  devices.projects = "8:17";
};

desktop.apps.vscode.entries.app.grants.repo = {
  purpose = "project";
  mode = "rw";
  source = {
    root = "projects";
    relative = "demo";
  };
  reason = "编辑数据盘上的 demo 项目";
};
~~~

`devices.<root>` 是挂载设备的 `MAJOR:MINOR` 标识。若注册 root 是独立挂载点，必须提供设备标识；非挂载点 root 必须与其父目录处于同一挂载。运行时还会拒绝与当前 HOME 重叠的 root。

支持的通用文件用途如下。每个应用只开放自己策略中声明的用途：

- `grants.<名称>`：把指定路径持续挂载到 `/grants/<名称>`。
- `target.home`：将目录 grant 挂载到沙箱 HOME 内的相对路径，例如 `Downloads`。
- `share`：显式标记跨状态域共享的目录；相同来源必须使用相同模式和标识。
- `files.shared`：持续只读访问一个共享目录；与一次性 `files.import` 不同。
- `files.import`：入口支持 `--app-import`；也可将命令行传入的未授权文件交由文件选择器导入，文件在沙箱内只读。
- `files.export`：入口支持 `--app-export`，由宿主 chooser 依次选择私有 HOME 的源文件和宿主 HOME 的目标目录，再确认沿用源 basename 的最终路径后复制导出；提交不覆盖已存在的目标。

### XDG 应用互相调用

图形入口默认获得可选权限 `xdgOpen = "host"`。它在沙箱私有目录提供 `xdg-open`，放在 `PATH` 最前端。未声明默认文件处理器的入口会代理 Portal `OpenURI` 和 `OpenFile`，并强制 GIO 使用 Portal；启用本地默认文件处理器的入口只代理 `OpenURI`，`xdg-open` 的本地路径和本机 `file:` URI 会在当前沙箱调用该处理器，其它 URI 继续交给宿主 Portal。Portal Settings、FileChooser 或 `xdgOpen` 任一功能会将 `org.freedesktop.portal.Desktop` 以 exact selector 加入服务激活规则；这不会开放 Portal 方法或 `talk`。`talk` 只授权普通 D-Bus 访问，不能单独启动服务；服务激活规则也不会代替各功能的窄 `client_calls` 和广播规则。D-Bus 权限以类型化计划传给代理，launcher 在 0700 runtime 子目录中独占创建 0600 JSON 配置并使用代理 v1 schema 启动。

本地默认处理器的入口不开放 `org.freedesktop.portal.OpenFile`。应用直接调用该 Portal 方法会被拒绝；经 `xdg-open` 打开的本地路径仍沿用当前入口已有的 HOME 和文件授权。入口未选择带默认打开能力的 backend，或将 `fileManager` 设为 `null` 时，保留原有 Portal `OpenFile` 行为。宿主 MIME 默认项、宿主 `applications` 目录和 URI scheme handler 不会进入沙箱。

Firefox 还需要通过 `dbus` 代理自身的会话名称，才能在同构建共享沙箱中接收后续链接。`/org/mozilla/firefox/Remote.OpenURL` 的 callback 分别由 `inbound.backend.method_calls` 和 `inbound.peer.method_calls` 表达：backend 规则允许 backend 来源，peer 规则允许同 listener/backend 内的 Firefox peer；两者都限定唯一发送方发往 Firefox 自有名称或客户端 unique name。稳定版的 start 允许 `org.mozilla.firefox` 名称空间，Developer Edition 另允许 `org.mozilla.firefox_dev`，均包含基名及点分子名。`inbound.backend.unicast_signals` 可表达发往客户端的定向信号，未配置时不增加这类入站权限。Steam 使用精确 `see` 规则公开 launcher 实例 owner，并用 `inbound.peer` 允许同一代理 listener/backend 内的 SteamRT3 peers 精确交换 `Launch`、`SendSignal` 和签名为 `uu` 的 `ProcessExited`；三条消息规则限定 launcher 名称、对象路径和 interface，不开放 `ProcessExited` 广播或 launcher 的宽泛 `TALK` 权限。稳定版使用 `firefox`，Developer Edition 使用 `firefox-developer-edition`；两者都不开放宿主会话总线的其他服务。

app→app 的本地文件交接要求目标入口声明并启用 `files.import`；启动器会把 Portal 文档中的普通文件复制为沙箱内只读文件。目录授权仍应使用 grant。此权限不会把宿主 XDG 配置目录或完整用户会话总线挂入沙箱。若要关闭某个入口的宿主程序调用，可覆盖：

~~~nix
desktop.apps.firefox.entries.app.xdgOpen = lib.mkForce null;
~~~

反向的宿主机→app 使用安装包生成的 `.desktop` 项及其 `MimeType`，URI 还会按目标入口的 `schemes` 校验；本地文件要有匹配 grant，或目标应用允许 `files.import`。唯一的协议 handler（如 `codex`、`steam`、`tg`）由基础配置通过 `xdg.mime.defaultApplications` 提供默认关联；HTTP/HTTPS 等多浏览器冲突的默认项由主机配置选择，例如：

~~~nix
xdg.mime.defaultApplications = {
  "x-scheme-handler/http" = [ "firefox.desktop" ];
  "x-scheme-handler/https" = [ "firefox.desktop" ];
};
~~~

文件用途选项的具体名称和模式请以应用策略表及对应 `policy.nix` 为准。全局 `desktop.appPolicy.deny` 可禁止一类权限，例如：

~~~nix
desktop.appPolicy.deny = [ "network" "files" ];
~~~

拒绝列表支持权限表中的维度及 `files`。如果启用的入口需要或请求被拒绝的权限，配置评估会直接失败并指出冲突。

Steam 仅在需要手柄时配置单个控制器：

~~~nix
desktop.appPolicy.gamepad = {
  event = "event5";
  serial = "controller_serial";
};
desktop.apps.steam.entries.app.gamepad = "joystick";
~~~

`event` 指向 `/dev/input/event*` 下的事件节点；`serial` 必须匹配 udev 识别出的设备序列号。

### 状态与隔离边界

应用的持久 HOME 位于宿主用户的 `~/.sandboxes/<状态域>`，应用只看到自己的沙箱 HOME。各策略中的 `state.homeDirs` 会在入口启动时预建。不同应用默认使用不同状态域；ChatGPT 的 `app` 与 `shell` 共用 `chatgpt` 状态域。

普通应用不直接看到宿主 HOME 或完整宿主 `/nix/store`；运行闭包以只读方式提供。沙箱会创建私有的 `/tmp`、`/run`、`/etc` 和 `/dev/shm`，使用独立进程、挂载等命名空间，并丢弃 Linux capabilities。未开放宿主网络时会隔离网络命名空间；未开放 `nested` 时会禁用沙箱中的用户命名空间。显示、音频、D-Bus 服务、设备和文件仅按入口策略挂载或代理。

开放 `nested` 的入口会在私有 `/etc` 中生成 `passwd`、`group` 及网络策略允许的 `hosts`、`resolv.conf`，随后将该 tmpfs 重新挂载为只读。这样 Steam 的 pressure-vessel 等嵌套沙箱可以再次绑定这些文件。

应用闭包在构建期复制为 store 视图，运行时通过一个目录 FD 只读绑定到沙箱 `/nix/store`；视图只含当前入口 closureInfo 列出的 store 对象。FHS linker cache 和配置也在构建期生成并以只读链接提供，应用启动不再重写 `/etc/ld.so.cache` 或执行 `ldconfig`。ChatGPT 使用私有 Store。bootstrap manifest 按状态域提供有序 store roots 和 SHA-256 generation；构建期 registration 也包含完整 roots 并集，确保当前入口能离线复制同域其它入口的 roots。`app` 与 `shell` 使用相同 roots，因此互相启动不会覆盖对方的完成标记。launcher 在私有 Store 锁内检查外部 marker 和 root 对象，命中时跳过 bootstrap；成功初始化后会在私有 Store 中为 roots 建立 GC roots，再原子写入 marker。generation 更新时旧 roots 暂时保留，避免正在运行的旧入口丢失闭包。

`reuse-sandbox` 入口先改写参数并准备导入文件，再尝试向同 key 的 runner 转发；成功转发不遍历 grant 目录。只有取得主实例锁后才完整验证授权树和跨应用冲突，并把同一轮解析得到的目录 FD 交给 bubblewrap builder。等价冲突授权在一轮中复用目录树快照；缺失冲突路径允许继续，符号链接、mount boundary、设备或 I/O 错误会失败关闭。后续调用共享主实例的进程、IPC、挂载和临时目录命名空间。允许 `files.import` 的入口通过 FD 转发文件，并以只读方式挂载到实例专用导入目录。主实例授权验证失败时会释放锁、清理 socket 和导入 inbox。

需要采集启动数据时，可在启动命令前设置 `APP_LAUNCHER_TIMING=1`。启动器会向 stderr 输出单调时钟分阶段耗时、启用入口数和 grant 树快照规模；正常启动不输出这些诊断记录。

宿主网络权限允许应用连接本机网络服务。Wayland、X11 和音频仍是宿主服务接口；策略只限制沙箱内提供哪些 socket 和 D-Bus 方法，不能把它们视为恶意同 UID 宿主进程的安全边界。启用 `route = "bypass"` 的入口必须属于 `proxy-bypass` 组；对应服务未启用或授权文件路径有冲突时，评估或启动会失败。

系统会拒绝不同活动状态域之间重叠的文件授权。ChatGPT 的 `app` 和 `shell` 处于同一状态域，因此二者的授权必须完全一致；这可避免共享可写 HOME 的入口拥有不同文件访问范围。

### 托管应用文件管理器

入口可通过 `desktop.apps.<app>.entries.<entry>.fileManager` 选择已注册的后端 ID。设置为 `null` 会关闭该入口的文件管理器和它声明的默认文件关联；未注册的 ID 会在应用求值时报告对应应用、入口和缺失 ID。此字段控制入口闭包、可选配置挂载、独立启动命令和后端声明的桌面集成，不属于权限策略，也不会写入 v11 run plan。基础配置会为清单中启用的入口设置默认后端；主机可逐入口覆盖或关闭：

```nix
desktop.apps.firefox.entries.app.fileManager = "backend-id";
```

关闭默认值：

```nix
desktop.apps.firefox.entries.app.fileManager = lib.mkForce null;
```

选中后，入口内会提供后端声明的命令名。终端也可通过 `<app>-file-manager` 或 `<app>-<entry>-file-manager` 独立启动文件管理器。该命令沿用入口的 HOME、授权、状态域、环境和 Bubblewrap 计划，并保留交互式终端 I/O。传入的文件路径仍由入口的文件授权与导入策略处理。

后端在 `desktop.fileManager.backends.<id>` 注册启动 argv、命令名、运行依赖、环境变量、可选配置生成函数、配置挂载目标和额外闭包根。后端可选声明默认打开元数据；声明后，模块会为每个应用入口生成独立的 Desktop Entry 和 `mimeapps.list`。该入口将 `inode/directory`、共享 MIME 数据库中的普通文件类型和 `application/octet-stream` 默认交给所选处理器。配置生成函数可根据入口是否允许宿主 `xdgOpen` 调整行为。文件管理器仍只能访问入口 HOME 和已有授权路径；选择后端不会增加文件授权。

后端的默认打开元数据缺省为 `null`，自定义后端不会自动获得 MIME 关联。无 TTY 时使用元数据中的 argv 启动处理器，所需 Store 闭包会随入口保留。沙箱用户配置目录中的 `mimeapps.list` 仍可覆盖这些默认项。

启动器的 `app-host-chooser` 是后端声明的宿主命令。`--app-import` 固定为单文件模式；`--app-export` 使用文件选择、目录选择和终端确认。宿主传输 chooser 不依赖入口内的文件管理器命令，也不跟随入口的 `fileManager` 设置。

文件管理器后端自己的配置选项、配置内容和运行依赖由对应的 `modules/fileManager` 模块说明。设为 `null` 的入口不会生成普通文件管理器包装器或默认 MIME 关联；若该入口启用了 FileChooser，Yazi 运行时仍会并入主应用计划供 Portal 请求使用。

## 应用打包结构

新增应用通常使用以下文件：

~~~text
modules/apps/<app>/
├── default.nix       # 注册 NixOS 模块选项，通常调用 lib/mk-app-module.nix
├── package.nix       # 声明安装包、FHS 环境、启动命令和桌面项
├── policy.nix        # 入口、权限、文件用途和状态目录
├── update.sh         # 可选：查询非标准上游并更新 npins pin
└── npins/
    ├── sources.json  # npins 维护的依赖锁定数据，应提交
    └── default.nix   # npins 生成文件，不手动编辑
~~~

最小模块入口：

~~~nix
import ../lib/mk-app-module.nix {
  name = "example";
  description = "示例桌面应用";
  package = ./package.nix;
}
~~~

`mk-app-module.nix` 提供 `desktop.apps.example.enable`、`entries`、只读的 `package` 和 `windowRules` 选项。应用启用后会加入 `environment.systemPackages`；若 Niri 窗口规则选项存在，也会加入规则。需要模块专有配置时，可用 `extraOptions` 与 `extraConfig` 扩展；现有示例见 PeaZip 的 `sevenZipPackage` 和 Steam 的兼容工具包、防火墙选项。

### package.nix 与通用构造器

常见安装包通过 `npins` 锁定，再用公共构造器从包中解出文件并创建 FHS 运行环境、沙箱包装器、桌面项和图标：

~~~nix
{ pkgs, lib ? pkgs.lib, mkSandboxedApp ? import ../lib/mk-sandboxed-app { inherit pkgs lib; } }:

let
  sources = import ./npins;
in
mkSandboxedApp.electronApp {
  pname = "example";
  version = "1.0.0";
  src = { deb = mkSandboxedApp.fetchWithRetry sources.example; };
  execPath = "opt/example/example";

  # 应用运行时访问由 policy.nix 声明；这里不设置旧版 sandbox 字段。

  desktop = {
    desktopName = "示例应用";
    genericName = "Utility";
    comment = "运行于 Bubblewrap 沙箱中的示例应用";
    categories = [ "Utility" ];
    icon = "example";
  };
}
~~~

构造器选择：

| 构造器 | 默认 FHS 基底 |
| --- | --- |
| `base` | 必须显式提供 `fhsBase`；适合自定义运行时和多架构场景。 |
| `desktopApp` | `desktop-gui` |
| `electronApp` | `desktop-gui-electron-media` |
| `firefoxApp` | `desktop-gui-media`，并设置 Firefox 默认环境和图标处理。 |
| `qt5App` | `desktop-gui-electron-media-xcb-qt5` |
| `qt6App` | `desktop-gui-electron-media-xcb-qt6` |
| `webkitApp` | `desktop-gui-webkitgtk` |
| `dotnetApp` | `desktop-gui-dotnet` |
| `wineApp` | `desktop-gui-wine`；开启 `wine.dxvk` 时扩展 DXVK 依赖。 |

`fhsBase` 可用 `mkSandboxedApp.extend` 增加包；`base` 还可用 `mkMultiFhsBase` 声明 32/64 位双架构依赖。`combine` 会传播 Qt 主版本，并拒绝把 Qt 5 与 Qt 6 基底合并；Qt 应用的自定义 `fhsBase` 必须从匹配版本的基底组合或扩展。旧的 `qtApp` 和双版本 `fhsBases.qt` / `desktop-gui-electron-media-xcb-qt` 已移除，调用方必须迁移到 `qt5App` 或 `qt6App`，以便评估时检查版本错配。源码格式是带类型键的 attrset：`{ deb = ...; }`、`{ tarball = ...; }`、`{ zip = ...; }`、`{ nsis = ...; }`、`{ inno = ...; }`、`{ msi = ...; }` 或 `{ custom = ...; }`。Windows 安装包会在构建期无头解包。

常用声明字段包括：

- `pname`、`version`、`src` 和 `execPath`；Wine 应用使用 `winExecPath`。
- `env`：静态环境变量 attrset；HOME、PATH、显示、XDG、D-Bus、动态链接器和代理相关环境由策略层管理。
- `preRunHooks`、`postUnpackHooks`、`postBuildHooks`、`fhsExtraCommands`：静态字符串列表；`runInDirectory` 用于指定启动工作目录。
- `desktop`、`icons`、`aliases`、`windowRules`：桌面项、图标、命令别名和窗口规则。
- `multiArch`、`multiPkgs`、`includeClosures`：FHS 构建选项。

Wine 构造器的设置集中在 `wine` attrset 中，包括 `package`、`arch`（`win64` 或 `win32`）、`dxvk`、`fonts`、`registry`、`regFiles`、`dllOverrides`、`drives`、`tricks`、`dpi`、`waitWineserver` 和 `debug`。字段定义和默认值见 [types.nix](./lib/mk-sandboxed-app/types.nix)，Wine 前缀和启动器实现见 [mk-wine-launcher.nix](./lib/mk-sandboxed-app/mk-wine-launcher.nix)。

## npins 依赖维护

新增应用的上游源码和安装包版本应优先由应用自己的 `npins/` 管理，不要在 Nix 表达式中手写不稳定 URL 或哈希。提交 pin 更新时应包含 `sources.json`；不要提交 `default.nix` 的修改，它由 npins 工具生成。

在开始添加、更新或维护 pin 前，先阅读项目指南：[npins CLI](../../docs/npins/cli.md)、[产物使用](../../docs/npins/usage.md)、[测试指南](../../docs/npins/testing.md)。

初始化新 pin 目录并添加来源：

~~~sh
mkdir -p modules/apps/example/npins
npins -d modules/apps/example/npins init --bare
npins -d modules/apps/example/npins add github --at v1.0.0 owner repository
~~~

若上游通过普通 tarball 发布，可使用 npins 支持的 tarball 类型。依赖更新方式取决于上游：标准 Git/GitHub 源由 npins 更新；厂商 API、APT 索引或多架构下载需要时可在应用目录提供 `update.sh`。

应用包从目录导入 pin，并将其交给公共下载器；`fetchWithRetry` 支持 npins pin、带哈希的下载项或本地路径：

~~~nix
let
  sources = import ./npins;
in
{
  src = { deb = mkSandboxedApp.fetchWithRetry sources.example; };
}
~~~

`NPINS_OVERRIDE_<NAME>` 可在本地开发时将 pin 覆盖到本地源码路径。不要通过编辑 `sources.json` 哈希来替换依赖。

`scripts/update-npins.sh` 会扫描 `modules/` 下包含 npins 产物的目录；`modules/apps/lib/npins` 固定公共 Rust runtime 使用的 `shaogme/xdg-dbus-proxy` 源码，与应用目录的 pin 一样由 npins 管理。该包采用上游 `Permissive No-Anthropic License`，构建保留 LICENSE 并将许可证标记为 `LicenseRef-NoAnthropic-1.0`。有应用 `update.sh` 时脚本先运行该脚本，再执行 `npins upgrade` 和 `npins update`。脚本参数会传给自定义更新脚本和 `npins update`。批量脚本会先执行不带预览参数的 `npins upgrade`，因此 `scripts/update-npins.sh -n` 仍可能更新生成文件。单独预览上游版本检测可运行该应用脚本支持的 `-n` / `--dry-run`；具体支持方式以脚本实现为准。

## 检查与测试

修改应用模块或权限策略时，使用项目中已有检查：

~~~sh
# 检查所有应用的策略和启动计划
nix-build tests -A sandboxSecurityCheck --no-out-link

# 运行桌面应用 VM 集成测试
nix-build tests -A appsVM --no-out-link

# 在 steam-shell 中离线验证嵌套 Bubblewrap 挂载
nix-build tests -A steamVM --no-out-link

# 对指定主机做配置静态检查和 VM 测试
nix-build tests -A home-7950x.staticCheck --no-out-link
nix-build tests -A home-7950x.vmTest --no-out-link
~~~

ChatGPT 还有专用的静态检查、包构建和私有 Store VM 测试，命令及运行边界见 [ChatGPT README](./chatgpt/README.md)。`tests/default.nix` 是项目测试入口；测试目标及应用配置以该文件和各测试定义为准。

## 公共实现索引

- [apps/default.nix](./default.nix)：自动导入应用模块。
- [lib/mk-app-module.nix](./lib/mk-app-module.nix)：NixOS 选项、应用启用、别名和窗口规则集成。
- [lib/policy.nix](./lib/policy.nix)：权限维度、授权校验和运行计划编译。
- [lib/system-policy.nix](./lib/system-policy.nix)：全局拒绝列表、数据根、游戏手柄和跨状态域授权检查。
- [lib/managed.nix](./lib/managed.nix)：每个入口的挂载清单、环境、服务代理和启动计划。
- [lib/rust-runtime.nix](./lib/rust-runtime.nix)：离线构建并测试 Rust launcher、singleton runner 和 Portal opener。
- [`rust/crates/app-launcher`](../../rust/crates/app-launcher)：宿主入口编排、路由组切换、transfer 与沙箱生命周期。
- [`rust/crates/app-instance-runner`](../../rust/crates/app-instance-runner)：沙箱内的长期应用进程和参数转发代理。
- [`rust/crates/xdg-open-portal`](../../rust/crates/xdg-open-portal)：Portal `OpenURI` / `OpenFile` 客户端，安装为沙箱内的 `xdg-open`。
- [lib/fetch-with-retry.nix](./lib/fetch-with-retry.nix)：带哈希验证的重试下载器，支持断点续传。
- [lib/mk-sandboxed-app/](./lib/mk-sandboxed-app/)：源码解包、FHS 构建、启动器、Wine 和桌面项构造器。
