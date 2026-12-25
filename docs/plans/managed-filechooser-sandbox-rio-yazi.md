# 托管 FileChooser 沙箱内运行终端与 Yazi 实施方案

- 状态：实施中，待 AppsVM 验收完成
- 日期：2026-12-25
- 范围：托管应用发起的 Portal FileChooser
- 兼容策略：允许破坏性更改；一次性删除旧的宿主终端 PTY 转发路径

## 目标

托管应用的 FileChooser 与目录默认打开采用相同的运行边界：配置的终端和 Yazi 都在发起请求的应用现有 Bubblewrap namespace 内运行。两条路径读取同一组应用可见的终端/Yazi 配置，窗口仍由桌面合成器显示。`modules/apps` 只依赖通用 `terminalExecutable` 配置，并将终端挂载为 `/run/app-bin/terminal`。

保留现有的 Portal 请求身份绑定、活动 session 校验、初始目录限制、文件授权检查、结果文件身份检查、选择数量校验和取消语义。FileChooser 不新建 Bubblewrap，也不扩大应用对 HOME、授权目录、D-Bus 或宿主配置目录的访问。

## 当前实现

- 已完成旧链路移除：dispatcher 不读取 `TERMCMD`，不启动宿主终端或 client；runner 直接在现有 sandbox namespace 中启动固定 chooser launcher。
- Yazi backend 提供 `terminalExecutable`、终端配置 mounts 与运行时 roots；apps 模块将终端暴露为 `/run/app-bin/terminal`，并将多份只读配置 mount 放入 chooser 入口。当前 Yazi backend 的具体终端仍由系统终端模块配置。

## 目标运行链

```text
应用中的 FileChooser 请求
  -> Desktop Portal / termfilechooser
  -> 宿主 managed-filechooser-dispatcher
  -> dispatcher 通过现有 session endpoint 发送 invocation 并等待完成状态
  -> 活动 app-instance-runner
  -> 应用沙箱内的 managed-filechooser-launcher
  -> 配置的终端（Wayland 窗口）
  -> Yazi（终端创建的 PTY）
```

dispatcher 不再为托管请求启动宿主 Rio。runner 仍是活动沙箱中的唯一启动入口；Rio 和 Yazi 继承同一份应用环境、挂载、授权、用户和 namespace。

非托管桌面调用没有活动应用 namespace，继续使用后端 `portalChooser` 的宿主 fallback。`--app-import` / `--app-export` 继续使用 `hostChooser`，不并入 Portal FileChooser 路径。

## 实施步骤

### 1. 提供沙箱可见的 Rio 配置

1. 终端模块暴露只读的生成配置目录，避免从宿主 `/etc` 或用户 HOME 读取运行时配置。
2. 将 Yazi 与终端配置分别通过只读 config mount 暴露；保留 `XDG_CONFIG_HOME=/run`，使各应用按 XDG 规则读取配置。当前终端 backend 使用 `/run/rio`。
3. 将终端配置引用的主题、字体或背景资源加入入口闭包，并确认资源路径在沙箱内有效。
4. 将后端的单一 `configDirectory/configTarget` 表达调整为可声明多个只读配置挂载的接口；更新所有后端定义和测试 fixture。不得把整个宿主 `/etc/xdg` 或 HOME 挂入沙箱。

### 2. 在 Nix 侧定义沙箱内 FileChooser launcher

1. 为 Yazi FileChooser backend 生成一个固定入口的 launcher，例如 `/run/app-bin/managed-filechooser-launcher`。
2. launcher 使用 `terminalExecutable`，在沙箱中以 `--app-id=termfilechooser`、`--title-placeholder=termfilechooser` 和 `-e` 启动 `/run/app-bin/yazi`，并原样传递 runner 生成的 chooser 参数。
3. 将 launcher、配置终端、Yazi 及运行依赖加入 chooser-enabled 入口的闭包和只读 executable mounts。即使入口将普通 `fileManager` 设为 `null`，FileChooser 仍必须携带这些运行时和配置。
4. 让目录默认打开与 FileChooser 共用终端配置来源和终端配置 mounts。已有 TTY 时直接运行 Yazi 的行为可以保留；无 TTY 时继续在沙箱内启动配置完整的终端。

### 3. 简化托管 dispatcher 与 IPC

1. `managed-filechooser-dispatcher` 对托管请求直接连接 session endpoint、构造并发送 `FileChooserInvocation`，然后等待 runner 完成；移除托管路径上读取 `TERMCMD`、启动终端和启动 client 子进程的逻辑。
2. 直接传输结构化 invocation，删除 base64 request token、`--managed-filechooser-request=...` 参数解析和只为 client CLI 服务的 `ChooserRequest` 转换层。
3. runner 收到请求后启动 `/run/app-bin/managed-filechooser-launcher`，等待 Rio 退出，并向 dispatcher 返回完成状态。Rio 负责创建 Yazi 的交互 PTY；Rust runner 不再创建或转交终端 PTY。
4. 删除内部 `managed-filechooser-client` 二进制及其 raw-terminal relay、窗口尺寸转发和终端信号处理代码。
5. 删除 `FileChooserTransport` 中 PTY FD 传递消息。保留 invocation 与完成状态交换；session 校验失败、dispatcher 断连或 UI 进程被中断时，应终止对应 chooser 子进程组并完成清理。
6. 保持 host dispatcher 的结果文件创建、路径检查、结果数量校验和输出写入逻辑。runner 继续执行目录选择的 `cwd-file` 补充逻辑。
7. 将 instance protocol 版本从当前 v3 提升到 v4，并拒绝旧版本。dispatcher 配置去掉 `clientCommand`，提升配置版本并拒绝旧格式；不保留旧 PTY relay 兼容分支。无需新增 app-plan JSON 字段时保持 plan v8；如果实现需要新增结构化字段，再单独提升 plan schema 版本。

### 4. 窗口和权限行为

- Rio 使用 `termfilechooser` app-id 和 title placeholder，保持 Niri 对话框窗口规则。
- Rio 通过应用现有的 Wayland display mount 连接合成器。配置校验需保证启用托管 FileChooser 的入口拥有显示权限；不为 Rio 额外开放网络或 D-Bus 权限。
- FileChooser 的 Yazi 继续只访问入口 HOME 和现有 grants。宿主 dispatcher 仍是结果文件的最终验证者。
- 如果一个入口没有显示权限，不得尝试静默回退到宿主 Rio；配置求值应报告不满足的权限组合。非托管调用仍走宿主 fallback。

## 主要代码位置

| 位置 | 计划改动 |
| --- | --- |
| `modules/terminal/rio.nix` | 暴露生成的只读 Rio 配置目录及依赖资源。 |
| `modules/fileManager/backends.nix` | 将单配置挂载接口改为多配置挂载接口，或增加等效的额外配置挂载字段。 |
| `modules/fileManager/yazi/default.nix` | 注册沙箱内 chooser launcher，提供 Rio/Yazi 配置挂载和运行依赖。 |
| `modules/apps/lib/managed.nix` | 将 chooser launcher、配置终端、配置目录和依赖装入对应入口计划；普通 fileManager 关闭时仍提供 chooser 运行时。此模块通过 `terminalExecutable` 保持终端实现无关。 |
| `modules/fileChooser/default.nix` | 移除 dispatcher 配置中的 `clientCommand`，更新严格配置版本。保留非托管 fallback。 |
| `rust/crates/managed-filechooser/src/dispatcher.rs` | 托管路径直接发 IPC 请求并等待完成；移除宿主 terminal/client 子进程启动。 |
| `rust/crates/managed-filechooser/src/client.rs` 等 | 删除 client PTY relay 二进制和实现。 |
| `rust/crates/app-instance-protocol` | 改为 invocation/完成状态协议，删除 PTY FD 传递并提升版本。 |
| `rust/crates/app-instance-runner/src/file_chooser.rs` | 启动沙箱内 launcher，等待 UI 退出，处理断连和子进程组清理。 |
| `modules/apps/README.md`、`rust/README.md` | 更新托管 FileChooser 进程位置、协议、配置和 fallback 描述。 |

## 验证计划

实施验收执行以下验证：

1. **Nix 静态评估**：确认 FileChooser enabled 的入口含 `/run/app-bin/yazi`、chooser launcher、`/run/yazi`、`/run/rio` 和 Rio 闭包；`fileManager = null` 的入口也满足这些条件；缺少 display 权限时得到明确断言错误。
2. **Rust 单元与协议测试**：覆盖 v4 invocation/完成状态交换、旧版本拒绝、坏 session 拒绝、client 断连时子进程组清理、取消和 runner 失败状态。
3. **VM FileChooser 测试**：更新现有 `apps-vm.nix` PTY relay 断言，改为确认 launcher、Rio probe 和 Yazi probe 全部位于活动应用 namespace；覆盖文件、目录、多选、保存、取消、grant 越界和并发请求。
4. **图形验收**：分别从托管应用的 FileChooser 和无 TTY 目录打开启动 Rio/Yazi；确认两边都不出现 Rio 配置提示、Rio/Yazi 的配置与背景一致、输入/窗口尺寸正常、关闭窗口后 Portal 请求正确返回。
5. **fallback 验收**：确认非托管 Portal 调用仍使用宿主 `portalChooser`，`--app-import` / `--app-export` 仍使用宿主 `hostChooser`。

## 完成条件

- 托管 FileChooser 中 Rio 和 Yazi 的进程 namespace 与请求应用一致。
- chooser 请求期间不再启动宿主 Rio 或 `managed-filechooser-client`。
- FileChooser 与目录打开读取同一份应用内终端/Yazi 配置，不出现缺失终端配置提示。
- 现有授权、session、结果校验、取消和非托管 fallback 行为通过上述验证。
- v3 IPC 与旧 dispatcher 配置明确拒绝，不引入兼容路径。
