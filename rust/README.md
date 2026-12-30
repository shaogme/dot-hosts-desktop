# Rust 运行时组件

`rust/` 是托管桌面应用运行时的 Rust workspace。它为上层 NixOS 应用模块提供计划校验、宿主侧启动编排、bubblewrap 参数构造、文件授权与传递、重复打开策略、实例通信，以及桌面 URI Portal 客户端。Nix 包定义位于 [`modules/apps/lib/rust-runtime.nix`](../modules/apps/lib/rust-runtime.nix)，会以整个 workspace 构建运行时。

这些 crate 面向 Linux/Unix 桌面环境：文件描述符、Unix domain socket、Linux mount ID、设备节点和 bubblewrap 都属于运行时设计的一部分。

## 组件关系

```mermaid
flowchart TD
    Nix[ Nix 应用模块生成 JSON 计划 ] --> L[app-launcher]
    L --> P[app-plan]
    L --> F[app-safe-fs]
    L --> T[app-transfer]
    L --> S[app-sandbox]
    S --> F
    S --> T
    S --> H[app-instance-host]
    H --> IP[app-instance-protocol]
    H --> F
    H --> P
    R[app-instance-runner] --> IP
    X[xdg-open-portal] -. 桌面 OpenURI / OpenFile .-> D[Desktop Portal]
    C[termfilechooser-rs hybrid pipeline] -. FileChooser .-> D
    C --> R[app-instance-runner in active sandbox]
    C --> V[managed-filechooser grant validation]
    R --> T[Configured terminal]
    T --> Y[Yazi PTY]
    S --> B[bubblewrap]
    W[Waybar] --> WD[waybar-data stream client]
    WD --> WS[waybar-data user service]
```

启动器的主要路径是：读取并校验计划，按 `repeatOpen` 选择同构建沙箱复用、Niri 窗口激活或独立启动；再构造轻量授权路径映射并准备文件导入。复用模式成功转发时不完整解析授权目录；只有成为主实例或启动独立沙箱时，才完整解析授权目录和冲突目录一次。解析得到的目录 FD 直接交给 bubblewrap builder。ChatGPT 随后按状态域 bootstrap generation 检查私有 Store；generation 和 roots 已就绪时跳过 bootstrap bubblewrap。Portal opener 是独立入口，由应用计划把它放进沙箱并通常安装为 `xdg-open`。

## Crate 索引

| Crate | 类型 | 职责 |
| --- | --- | --- |
| [`app-plan`](crates/app-plan) | 库 | 定义计划、挂载、授权和重复打开策略类型；解析 JSON 并检查版本、字段、路径、命令及挂载来源。 |
| [`app-logging`](crates/app-logging) | 库 | 为 Rust 运行时提供统一 tracing subscriber、JSON Lines/text 格式、级别过滤及事件 writer。 |
| [`app-safe-fs`](crates/app-safe-fs) | 库 | 以目录文件描述符逐段打开路径，拒绝符号链接和非规范路径；检查文件身份、owner、mode 和 mount ID；在一次授权解析中缓存等价目录树快照；解析授权目录、图形设备 sysfs 路径和 Xauthority。 |
| [`app-transfer`](crates/app-transfer) | 库 | 将 argv 中的路径和 URI 映射到授权路径；通过文件选择器导入文件，或把私有 HOME 中的单文件显式导出到宿主 HOME。 |
| [`qq-clipboard-bridge`](crates/qq-clipboard-bridge) | `cdylib` + 库 | 通过 Xlib selection hooks 和 Wayland data-control 在 QQ 的 XWayland clipboard 调用与 Wayland 剪贴板之间传递受限大小的数据。 |
| [`app-instance-protocol`](crates/app-instance-protocol) | 库 | 定义单实例请求与 runner bridge 协议、长度前缀帧、Unix socket 和文件描述符传递。 |
| [`app-instance-host`](crates/app-instance-host) | 库 | 管理每用户实例目录、锁、请求/bridge socket、请求校验、导入 inbox 和运行期间的 Nix GC roots；将获准的请求转发给 runner。 |
| [`app-instance-runner`](crates/app-instance-runner) | 库 + 二进制 | 在沙箱内启动主应用，接收并启动转发命令，以及在 FileChooser 请求时于活动 namespace 中启动配置的终端 launcher；回收子进程，并在应用及请求结束后返回主应用状态。 |
| [`app-sandbox`](crates/app-sandbox) | 库 | 将阶段计划和已打开的描述符转换成 bubblewrap 参数；准备隔离命名空间、环境、挂载、设备、生成文件及可选 seccomp filter。 |
| [`app-launcher`](crates/app-launcher) | 库 + 两个二进制 | `app-launcher` 协调计划、路由、文件传递、重复打开策略、D-Bus proxy 和 bubblewrap；`app-launcher-scope` 为 desktop FileChooser 入口发布临时 desktop identity，并在命名 transient user scope 中运行 launcher。 |
| [`xdg-open-portal`](crates/xdg-open-portal) | 库 + 二进制 | 将非文件 URI 交给桌面 `OpenURI` Portal；可将本地常规文件或目录交给入口内的默认处理器，未配置处理器时再使用 `OpenFile` Portal。 |
| [`waybar-data`](crates/waybar-data) | 库 + 二进制 | 为 Waybar 统一采集 CPU、内存、网络、蓝牙、音频、背光、电池、功耗、时钟、媒体、游戏模式和 Niri 状态；通过带版本的 Unix socket 提供 JSON Lines 快照流。 |
| [`managed-filechooser`](crates/managed-filechooser) | 库 + 测试 CLI | hybrid pipeline 调用库接口，以动态 app ID 查找 registry 并连接活动 runner；目录 FD、no-follow 和 mount ID 检查 grant 对象。生产 Portal 包不安装旧 argv dispatcher。 |

主要依赖方向如下：`app-launcher` 组合多个库并以既有安全日志 writer 提供事件 sink；各库只通过 tracing 产生事件，不初始化 subscriber。`app-sandbox`、`app-instance-host` 和 `app-transfer` 复用 `app-safe-fs` / `app-plan`；runner 依赖协议库和共享日志 crate。`xdg-open-portal` 使用共享日志 crate、serde 与 zbus。托管 D-Bus 代理由 `modules/apps/lib/xdg-dbus-proxy.nix` 从共享 npins 固定的 shaogme 源码构建。

## 构建与开发检查

在 `rust/` 目录下可以使用 Cargo：

```sh
cargo build --workspace
cargo build --workspace --release
cargo fmt --all --check
cargo clippy --offline --workspace --all-targets -- -D warnings
cargo test --workspace
```

离线 Clippy 需要依赖已缓存。仓库的 Nix 包使用 `Cargo.lock` 锁定依赖，构建整个 workspace，并在 `doCheck` 阶段运行格式检查、离线 Clippy 和 workspace 测试。

## 命令行入口

### `app-launcher`

```text
app-launcher --manifest PLAN --bubblewrap BWRAP --proxy PROXY --chooser CHOOSER --wrapper-root STORE-PATH [--niri NIRI] -- [ARG ...]
```

五个必需路径参数都必须提供且不能重复；`--niri` 只由 `activate-window` wrapper 提供。`--wrapper-root` 是当前 wrapper 的真实 Nix store 对象路径，用于主实例运行时建立 GC root。`--` 之后的参数作为应用 argv 处理。Nix 包装脚本会传入 JSON 计划、bubblewrap、共享 pin 构建的 `xdg-dbus-proxy`、宿主 `app-host-chooser` 和实际选定的 Niri 二进制路径；日常使用通常通过生成的应用 launcher，而不是直接调用此命令。

对于名为 `app` 的入口，单独传入 `--app-import` 会在宿主 Yazi 中选择一个文件并导入一个文件；单独传入 `--app-export` 会分别在 Yazi 中选择应用私有 HOME 的源文件和宿主 HOME 的目标目录，再在宿主终端确认最终目标路径。导出文件名沿用源 basename，已存在的目标不会被覆盖。其他参数交由计划中的应用命令处理。

`app-host-chooser --mode file|directory --initial-path ABSOLUTE-PATH --result-file ABSOLUTE-PATH` 是启动器使用的宿主接口。正常结果必须是一条绝对 UTF-8 路径；取消写入空结果，多条结果和格式错误会被拒绝。Yazi 结果通过私有临时文件返回，不经过 stdout。确认接口为 `app-host-chooser --confirm-export --source ABSOLUTE-PATH --destination ABSOLUTE-PATH`。

FileChooser 的 hybrid route 在固定上游 `termfilechooser-rs` `RequestPipeline` 上按 Portal `app_id` 分流。`app-launcher-scope` 校验 manifest 中的 app/entry，生成 128 位 session ID 和独立 unit nonce，在宿主 `XDG_DATA_HOME/applications` 原子发布临时 desktop identity，再用 `systemd-run --user --scope --collect` 启动 `app-launcher`。XDP 1.22.1 从调用 PID 所属的 unit 找到桌面文件并将动态 app ID 放进 `PortalRequest`。managed ID 按 registry app/entry 和尾部 session ID 精确匹配；已识别的 managed request 若 session、entry 或 grant 校验失败会失败关闭。它通过 `app-instance-protocol` 的 chooser IPC 发送结构化 invocation 给活动 runner。runner 在原 Bubblewrap namespace 中启动固定 launcher 和 Yazi PTY，沿用 `/run/yazi` 配置，不新建沙箱。launcher 使用同一 ID 独占创建 0700 session 目录，将目录 FD bind 到 `/run/app-filechooser`，并在 app 环境设置 `MANAGED_APP_SESSION_ID`；Portal 不读取调用方 environ。桌面 identity 在 scope 结束后按 inode 清理。

managed path validator 只把 host mapping 用于 grant 检查：以目录 FD/no-follow 方式确认对象类型、mount ID、grant mode 和结果数量，随后返回 chooser 提交的 caller namespace 路径。公共 response validator 仍检查 Portal 字段、路径结构、filters、choices 和 writable；host route 则继续做宿主 filesystem 检查。非托管桌面应用由上游 `BackendRuntime` 走 host executor。Yazi host adapter 通过 NUL 结尾结果协议交付路径；Yazi 当前行式输出不能无损表示含换行的文件名，因此 adapter 拒绝歧义结果。`open-multiple-directories` 不在默认 route 中。`--app-import` / `--app-export` 仍使用宿主 transfer chooser。

保留的 `managed-filechooser-dispatcher --config CONFIG.json -- PORTAL-ARG-1 ... PORTAL-ARG-7` 仅用于本地 crate 测试，不安装在生产 Portal package 中。生产 JSON registry 使用版本 `4`；Serde 拒绝未知字段。运行时结果文件限制为 1 MiB，并检查创建时的 device/inode、owner、link count 和权限。instance protocol 当前为版本 `4`，旧版本明确拒绝。

### `app-instance-runner`

```text
app-instance-runner SOCKET-PATH -- COMMAND [ARG ...]
```

socket 路径必须是绝对路径，长度不超过 107 字节且不能含 NUL；分隔符之后必须有非空命令。runner 连接宿主 bridge 后启动初始应用。启动宽限期结束后，它接收宿主转发请求，以不继承标准输入/输出/错误的子进程运行，并等待主应用及已转发子进程退出。

### `xdg-open-portal`

```text
xdg-open [--local-handler PATH] URI|FILE [URI|FILE ...]
```

只有单独的 `-h` 或 `--help` 被视为帮助参数；开头的 `--` 可用作参数分隔符。普通 URI 通过 Portal `OpenURI` 发送。本地文件路径或本机 `file:` URI 在传入 `--local-handler` 时交给该入口内的处理器，否则通过 `OpenFile` 发送文件描述符。仅支持本机 `file:` URI（空主机名或 `localhost`）；本地目标必须是常规文件或目录。

### `waybar-data`

```text
waybar-data daemon
waybar-data stream <module>
```

用户服务运行 `daemon`，在 `$XDG_RUNTIME_DIR/waybar-data/collector.sock` 上提供版本化 JSON Lines 协议；socket 目录和文件只允许当前用户访问。Waybar 的每个 `custom` 模块运行 `stream` 客户端并保持订阅，客户端收到 daemon 重启或断连后会退避重连。daemon 共享采集器与最新快照，单个数据源不可用时只影响对应模块。模块名由 crate 内的白名单校验，输出字段为 Waybar 可消费的 `text`、`tooltip`、`class`、`alt` 和 `percentage`。

本地采样读取 `/proc` 和 `/sys`；桌面状态从 session/system D-Bus、PulseAudio 协议和 Niri IPC 获取。NixOS 配置位于 `desktop.bar.waybar.data`，服务单元为用户级 `waybar-data.service`。主机静态验收会构建 Waybar 配置引用的数据包：

```sh
nix-build tests -A 'virtual-box.staticCheck'
```

## 计划 JSON

计划根对象只接受 `run` 和可选的 `bootstrap`。两个阶段都必须带有 `version`、`id`、`entry`、`domain`、`phase`、`capabilities`、`descriptors`、`namespaces`、`mounts`、`environment`、`cwd` 和 `command`。`version` 当前必须为 `11`；阶段标签分别为 `run` 和 `bootstrap`。如果存在 bootstrap，其 `version`、`id`、`entry` 和 `domain` 必须与 run 一致。v10 及更早版本计划会被当前 validator 拒绝。

`document-portal` mount 只接受 source `doc`、目标 `/run/user/@uid@/doc` 和读写模式。builder 会从当前 UID 的 runtime directory 安全打开该目录，再将其 bind 到沙箱。该 mount 保留 Document Portal 自身的文档访问控制，不由通用 HOME grant 表达。

`run` 还必须提供以下策略字段（即使内容为空，也不能省略）：

```text
enabled, repeatOpen, required, selected, permissions, reasons, grants,
deny, gamepad, schemes, transfers, bypassGid, homeDirs, busProxy,
aliasCommands, packageEnvironment, instance, seccomp, conflictGrants, logging
```

`enabled` 必须为 `true`。`busProxy` 是 `null` 或结构化策略对象，包含具名 `backends`、`defaultBackend`、`routes`、`deny`、`aliases` 和 `policy`；well-known 名称规则使用 `exact`、`namespace` 或 `pid_id`，策略 selector 也可使用 `unique`。`client_calls` 与 `backend_broadcast_signals` 规则包含 name，并可选 path、interface 和 member；`client_broadcast_signals` 规则包含 interface、member，并可选 path。`inbound.backend.method_calls` 和 `unicast_signals` 是后端发往客户端的回调和定向信号规则；`inbound.peer.method_calls` 和 `unicast_signals` 是同一代理 listener/backend 内已登记 peers 之间的消息规则。Peer 规则要求 sender、destination、interface 和 member，可选 path 和 D-Bus `signature`；validator 会检查 selector、名称、接口、方法、对象路径及签名类型语法。signature 存在时代理按完整签名匹配。运行时 JSON 继续使用 xdg-dbus-proxy config version 1。后端地址是动态 `session`，或固定的 `unix:path=/absolute/socket`。validator 也会检查 backend 唯一性及 default/route/alias 引用。`busProxy` 的完整值参与 repeat-open identity key。`repeatOpen.strategy` 是 `reuse-sandbox`、`activate-window` 或 `independent`；仅 `activate-window` 接受非空且去重的 `windowAppIds`。只有 `reuse-sandbox` 的 `instance` 为非空对象，其中包含绝对路径 `runner`、24 位小写 SHA-256 前缀 `key`、完整 `commands` allowlist、当前 key 文件路径、`nix-store` 可执行路径和按字典序排列且去重的 `runtimeRoots`。validator 会从规范化 JSON 重新计算 key，排除单次 `command`、`instance` 本身和诊断计数，并纳入所有允许命令及 runtime roots。桌面启动器和命令别名因此可使用相同构建身份。bootstrap 必须提供 `permissions`、`grants`、`busProxy: null`、`generation` 与 `roots`，并且不接受 run 专属字段。`generation` 是 64 位小写 SHA-256；`roots` 是按字典序排列且不重复的完整 `/nix/store/<对象>` 路径集合。

`enabledEntryCount` 是可选的诊断元数据，记录 Nix 评估时启用的入口总数，不参与授权判断。设置 `APP_LAUNCHER_TIMING=1` 会让 launcher 在 stderr 输出单行 `managed-app-timing` 记录，包含单调时钟测得的 transfer/forward、授权解析、bootstrap 和 bubblewrap 构造/启动耗时，以及启用入口数、目录快照数和快照条目数。成功转发的请求也会输出记录，其授权和 bubblewrap 阶段耗时为零。

`run.logging` 是必需对象，包含 `enabled`、`maxBytes`、`level` 和 `format`。级别为 `trace`、`debug`、`info`、`warn`、`error` 或 `off`；格式为 `json` 或 `text`。上限范围为 4 KiB 到 1 GiB，Nix 默认值是 16 MiB，默认级别和格式为 `info` / `json`。启用时，launcher 将统一 Rust 事件及应用 stdout/stderr 写入 `$HOME/.local/state/managed-apps/<id>/<entry>.log`，并限制文件大小；bootstrap 阶段不含 logging 字段。日志目录权限为 0700，日志和锁文件为 0600，路径组件以目录 FD 安全打开且拒绝符号链接。日志文件不可用时，launcher 通过 stderr 告警并继续启动应用。

当 stdin、stdout 和 stderr 都连接到 TTY 时，launcher 始终创建专用 PTY 并转发输入、输出、信号和窗口大小。输入与输出由独立 relay 泵处理；PTY 字节只在终端间转发，不写入应用日志。Rust 运行时结构化事件仍写入日志文件，关闭日志时仍保留完整交互终端语义。launcher 在 Bubblewrap 子进程中创建 session 并把 PTY 设为 controlling terminal，使应用的 stdio、`/dev/tty`、session ID 和前台 process group 对应同一个交互终端。无 TTY 时沿用普通 stdio 路径。

`conflictGrants` 按 `base`、`path`、`kind`、`mode`、`share` 和 `device` 聚合等价授权，每项以 `ids` 保存对应应用入口和 grant ID。授权解析只将明确的 `NotFound` 作为缺失冲突源；符号链接、mount boundary、设备不匹配和其它 I/O 错误都会失败并列出聚合 ID。

常见字段约束：

| 字段 | 含义与限制 |
| --- | --- |
| `command` | 非空 argv；第一个元素是绝对可执行文件路径。 |
| `cwd` | 绝对规范路径；不能包含空路径段、`.` 或 `..`。 |
| `namespaces` | 仅接受 `user`、`pid`、`ipc`、`uts`、`mount`、`cgroup`、`net`。 |
| `environment` / `packageEnvironment` | 环境变量名不能为空、不能含 `=` 或控制字符；值不能含 NUL。 |
| `schemes` | 允许传给应用的 URI scheme 名称；其余非 `file:` scheme 会被拒绝。 |
| `transfers` | 只接受 `import` 和 `export`。 |
| `homeDirs` | HOME volume 下需预建的相对目录。 |
| `seccomp` | `null` 或绝对 filter 文件路径。 |
| `gamepad` | `null` 或包含 `event`（如 `eventN`）与 `serial` 的设备身份。 |
| `mounts` | 每项包含唯一 `id`、`owner`、`kind`、`source`、绝对 `target`、`access`、非空 `reason` 和 `presence`；`presence` 为 `required` 或 `optional`。 |

未知字段会被拒绝。挂载目标和 ID 在同一阶段内必须唯一。`access` 为 `ro` 或 `rw`。以下挂载种类与 source 形状由 validator 支持：

| `kind` | `source` 形状 / 支持值 |
| --- | --- |
| `tmpfs` | `null` |
| `kernel` | `dev`、`proc`、`cgroup` 或 `store` |
| `volume` | 相对路径；运行时创建并绑定到 HOME 下的 `.sandboxes/<source>` |
| `closure` | `/nix/store/<closure-view>/store` 目录；其中每个目录项是完整的 `/nix/store/<名称>` 对象，运行时安全打开目录并以单个只读 FD bind 挂到 `/nix/store` |
| `link` | 绝对或相对 symlink 目标 |
| `generated` | `passwd`、`group`、`xauth`、`hosts` 或 `resolv.conf` |
| `grant` | `GrantSource` 对象；`base` 为 `HOME` 或绝对路径，`path` 为相对路径，`kind` 为 `file` / `directory`，并包含 `mode`、`purpose`、`reason`、`share`、`target`、`device` |
| `socket` | `wayland`、`pulse`、`x11` 或 `proxy` |
| `executable` | 绝对文件路径 |
| `device` | 绝对设备节点路径 |

实际计划通常由 [`managed.nix`](../modules/apps/lib/managed.nix) 生成，不建议手工拼接。JSON 结构和严格校验逻辑见 [`types.rs`](crates/app-plan/src/types.rs) 与 [`validation.rs`](crates/app-plan/src/validation.rs)。

公共应用装配器在构建期从 FHS 运行树生成只读 linker layout，包含匹配的 `ld.so.cache` 与 `ld.so.conf`。运行计划把它们链接到 `/etc` 以及 Nix glibc 使用的配置位置；启动脚本不再运行 `ldconfig`。ChatGPT 的私有 Store bootstrap 会复制该 layout，普通应用的 closure view 也包含它。

## 运行时行为与边界

### 沙箱与授权路径

- bubblewrap 参数会启用全套隔离、用户命名空间、父进程退出时终止及清空环境，并丢弃 capabilities。无交互终端时由 Bubblewrap `--new-session` 建立独立 session；连接交互终端时，launcher 为专用 PTY 的子进程先调用 `setsid()` 和 `TIOCSCTTY`，再启动 Bubblewrap，Bubblewrap 不重复创建 session。两种路径都保持独立 session 和 process group。计划不声明 `net` 时会共享宿主网络；计划声明 `net` 时保留网络命名空间隔离。除 `permissions` 含 `nested` 外会禁用嵌套 user namespace。
- 挂载源通过已验证的文件描述符绑定。文件系统遍历使用 `O_NOFOLLOW` 并检查 mount ID、owner 和文件身份；授权目录还会检查树内端点、子挂载以及不同授权之间的重叠。外部挂载授权需要声明匹配的设备号。
- 应用环境通过 `--clearenv` 重建。X11 模式会查找当前 display 对应的本地 `MIT-MAGIC-COOKIE-1` 记录，并生成只含所需 cookie 的沙箱 Xauthority 数据。
- 图形设备挂载会核对字符设备 major/minor 与 `/sys/devices` 下的 sysfs 目标，只构造对应设备及必要 PCI/driver 路径。
- `busProxy` 非空时，launcher 在独立的 0700 runtime 子目录写入独占创建、0600 权限的代理 v1 JSON 配置，再以 `--config` 和 readiness `--fd` 启动 `xdg-dbus-proxy`；session backend 指向当前 `$XDG_RUNTIME_DIR/bus`。计划 v11 的 `busProxy.policy.activation` 必须包含 `start` 和 `list` 两个数组。规则要求 `exact` 或 `namespace`、合法的 well-known `base` 和已声明的 `backend`，每组独立判重。显式启动始终需要 start，无 owner 的普通调用还须同时通过 start 和方法授权。枚举只按 list 过滤。activation 和策略都参与实例 key 计算。就绪后只把代理 socket 挂入沙箱。无策略时不写配置、不启动代理，也不挂载代理 socket。
- transfer 的路径改写只使用计划生成的轻量映射表，不遍历授权目录。`reuse-sandbox` 调用先准备改写参数和导入文件并尝试转发；成功转发不进行完整授权解析。主实例取得锁后完整解析一次，其它策略在启动前解析一次；builder 只消费这轮返回的授权 FD 和身份。
- 等价冲突源在一次解析中只递归扫描一次目录树，快照缓存不会跨启动保留。主实例授权失败时会释放锁、移除 socket，并清空本次导入 inbox。

### 启动计时

设置 `APP_LAUNCHER_TIMING=1` 可在 stderr 启用单行计时记录。`transfer_forward_us` 覆盖参数映射、导入准备和单实例 claim；`authorization_us` 覆盖 grant 端点与目录树检查；`bootstrap_us` 覆盖锁检查、必要的离线复制和 marker 提交；`bubblewrap_prepare_spawn_us` 覆盖最终 bubblewrap 参数构造与进程启动。记录还带有 `enabled_entries`、`tree_scans` 和 `tree_entries`，可用于按入口数量和扫描规模整理多次启动数据。`bootstrap_mode` 是 `none`、`warm` 或 `executed`，`outcome` 是 `forwarded` 或 `primary`。

### 文件参数与传递

- 已配置的 grant 路径会改写到沙箱挂载目标；`file:` URI 会解码并按本地路径授权。非 `file:` URI 必须匹配计划中的 `schemes`。
- 未授权但存在的本地文件，仅在计划允许 `import` 时可通过选择器导入；导入要求常规文件，内容会复制进 memfd，再以只读数据挂载给沙箱。符号链接和隐藏路径会被拒绝。
- 导出只接受私有 HOME 内 link count 为 1 的常规文件。目标必须位于宿主 HOME；写入临时文件后 fsync，并以不覆盖既有文件的 rename 提交。
- chooser 进程清空继承环境，只保留图形会话等显式白名单变量；敏感变量不会被传入。

### `reuse-sandbox` 实例通信

实例状态位于 `$XDG_RUNTIME_DIR/managed-apps/<key>`，目录要求当前用户拥有且权限为 0700。key 由除 `command`、key 自身和诊断计数外的运行计划字段、所有允许命令及 runtime roots 的规范化 JSON 计算；不同权限或应用构建使用不同锁。host 使用锁区分主实例和转发端，通过 UID peer credentials 验证 socket 对端，并按计划 allowlist 验证命令。请求帧使用 4 字节大端长度前缀和 JSON payload，最大 1 MiB；argv 以 Base64 保留非 UTF-8 Unix 字节，但拒绝控制字节；最多传递 32 个导入文件描述符。协议 v2 的 bridge 在转发日志启用时额外携带且严格校验 stdout/stderr 两个写端 FD；runner 把子进程输出送回宿主 logger。请求中的导入描述符仍会被剥离，导入内容复制到实例 inbox 并以只读文件形式挂载。

主实例取得 key 锁后，在启动 bubblewrap 前用计划指定的 Nix `nix-store` 为应用运行 roots 和当前 wrapper 建立 GC roots。root 路径位于实例 runtime 目录内，实例退出时删除；若 host 异常退出，下一次取得相同 key 锁的 launcher 会清理残留 root 再创建新 root。创建失败会终止启动，避免运行中的旧 wrapper 或应用闭包被 GC。

### `activate-window`

无参数调用在 grant 解析和 bubblewrap 启动前，使用计划列出的精确 Niri `app_id` 查找窗口。选择顺序为当前聚焦窗口、最近 `focus_timestamp`、最小窗口 ID。成功聚焦后重新查询并验证目标仍存在且已聚焦；验证失败时重试一次，再回退为独立沙箱启动。Niri IPC 不可用、JSON 无效或没有匹配窗口也会诊断后独立启动。每个 app entry 使用短期 runtime 锁，并在启动新沙箱后有界等待匹配窗口出现，以降低并发重复启动。带 URI、文件或其它 argv 的调用总是启动独立沙箱。

协议版本、限制和错误定义见 [`app-instance-protocol`](crates/app-instance-protocol)。host 与 runner 通过一字节确认值（`0` 拒绝、`1` 接受）协调请求。

### 私有 Store bootstrap

bootstrap manifest 为每个状态域提供统一的 generation 和 store root 集合。ChatGPT `app` 与 `shell` 使用同一集合，入口专有的 runner、字体配置和程序闭包一并纳入。launcher 在 `.sandboxes/<domain>-nix` 的锁保护下读取不挂载给应用的 marker，并检查所有根对象。marker、generation 与 roots 命中时跳过 bootstrap；冷启动、generation 变更或根对象缺失时执行离线复制。

bootstrap 成功后，launcher 在私有 Store 的 `nix/var/nix/gcroots` 中为 generation roots 建立受管 symlink，随后以临时文件、`fsync` 和原子 rename 更新 marker。旧 generation roots 保留，避免仍在运行的旧入口失去闭包；启动路径不会自动回收旧 roots。

## 当前实现注意点

计划中的挂载 `presence` 字段会被解析并保留，但 `app-sandbox` 当前没有按 `required` / `optional` 分支处理它；计划中列出的挂载都会进入构建流程。另一个边界是 `namespaces` 虽然校验了全部支持值，bubblewrap 构建器目前固定添加 `--unshare-all` 与 `--unshare-user`，只有是否包含 `net` 会改变网络命名空间参数。这些行为在调整计划 schema 或挂载语义前应一并核对。

## 源码入口

- [workspace 清单](Cargo.toml) 与 [锁文件](Cargo.lock)
- [应用启动编排](crates/app-launcher/src/startup.rs)
- [重复打开与 Niri 窗口选择](crates/app-launcher/src/repeat_open.rs)
- [bubblewrap 参数构造](crates/app-sandbox/src/builder.rs)
- [文件路径与授权检查](crates/app-safe-fs/src/path.rs)、[授权冲突处理](crates/app-safe-fs/src/grant.rs)
- [参数重写](crates/app-transfer/src/rewrite.rs)、[导入与导出](crates/app-transfer/src/transfer.rs)
- [单实例 host](crates/app-instance-host/src/manager.rs)、[runner](crates/app-instance-runner/src/serve.rs)、[协议帧](crates/app-instance-protocol/src/frame.rs)
- [Portal URI / 文件打开](crates/xdg-open-portal/src/cli.rs)、[D-Bus 调用](crates/xdg-open-portal/src/portal.rs)
