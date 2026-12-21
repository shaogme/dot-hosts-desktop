# ChatGPT Desktop

ChatGPT Desktop 由 `modules/apps` 自动发现，支持 x86_64 Linux。启用后会安装 `chatgpt` 图形入口和 `chatgpt-shell` 开发 Shell：

```nix
desktop.apps.chatgpt.enable = true;
```

项目授权按入口声明，并且 `app` 与 `shell` 必须完全一致，因为两者共享同一个状态域。公共应用配置会把开发仓库和待发送文件分别以项目读写、共享只读方式授权；也可按需覆盖：

```nix
desktop.apps.chatgpt.entries.app.grants.repo = {
  purpose = "project";
  mode = "rw";
  source.home = "Projects/example";
  reason = "编辑 example 项目";
};
desktop.apps.chatgpt.entries.shell.grants.repo = {
  purpose = "project";
  mode = "rw";
  source.home = "Projects/example";
  reason = "从 Shell 操作同一项目";
};
```

授权目录默认位于 `/grants/repo`。默认工作目录 `/workspace` 是 ChatGPT 私有工作区，不会自动包含授权项目。应用、Shell 都可访问同一个项目授权；要取消授权，停止两个入口并移除对应配置。已复制到应用私有卷中的内容不会自动删除。

## 入口与状态

| 命令 | 启用方式 | 主要权限 | 状态域 |
|---|---|---|---|
| `chatgpt` | `desktop.apps.chatgpt.enable = true` | Wayland、宿主网络、单个渲染节点、受过滤的桌面 Portal、开发 seccomp 规则；默认通知、StatusNotifier 托盘、Fcitx 输入法和系统字体 | `chatgpt` |
| `chatgpt-shell` | 随主应用安装 | 宿主网络、嵌套用户命名空间、开发 seccomp；无显示、图形、音频或 Portal | 与应用共享 `chatgpt` |
| `chatgpt-container` | `entries.container.enable = true` | 宿主网络、嵌套用户命名空间、seccomp、只读 cgroup、TUN | 独立 `chatgpt-container` |
| `chatgpt-vm` | `entries.vm.enable = true` | 嵌套用户命名空间、seccomp、KVM | 独立 `chatgpt-vm` |

容器和 VM 入口默认关闭。按需启用：

```nix
desktop.apps.chatgpt = {
  enable = true;
  entries.container.enable = true;
  entries.vm.enable = true;
};
```

它们有各自的 HOME、私有 Store 和工作区，不会继承普通应用的项目授权。每个入口的最终权限可以通过包的 `passthru.plans.<entry>.run` 检查。

## 私有数据和启动阶段

宿主数据映射如下：

| 宿主路径 | 沙箱路径 | 用途 |
|---|---|---|
| `~/.sandboxes/chatgpt` | `/home/chatgpt` | 登录状态、配置、工具和缓存 |
| `~/.sandboxes/chatgpt-nix/nix` | `/nix` | 私有 Nix Store、数据库和 GC roots |
| `~/.sandboxes/chatgpt-nix/workspace` | `/workspace` | 私有工作区 |
| 明确授权的 HOME 或注册根子路径 | `/grants/<授权名>` 或指定的 HOME 目标 | 当前入口访问指定项目或共享文件 |

冷启动或运行闭包变化时分成两个阶段。bootstrap 获得私有 Store 卷的写权限，并在无网络的 Bubblewrap 进程中只读访问宿主 `/nix/store`。它根据构建时生成的闭包注册清单离线复制运行所需闭包，不连接宿主 Nix daemon。应用阶段只挂载私有 Store，不暴露宿主 `/nix`。

manifest 为每个私有 Store 状态域生成有序的完整 store roots 集合和 SHA-256 generation。`app` 与 `shell` 的 roots 是同一个并集，包含各自运行时需要的闭包、字体配置、linker layout 和单实例 runner；构建期 registration 同样包含这组并集，任一入口首次启动时都能离线复制全部 roots。容器与 VM 有独立 generation。启动器取得 Store 锁后，检查位于 `~/.sandboxes/<domain>-nix`、不挂载给应用的 `bootstrap-generation` marker，并验证 roots 对象仍存在。marker 匹配且对象有效时跳过 bootstrap；marker 缺失或过期、对象被回收时重新初始化。

bootstrap 成功后，启动器在私有 Store 的 `/nix/var/nix/gcroots` 中登记 generation 对应的 roots，所有 root 登记完成并 `fsync` 后才原子更新 marker。这样 `nix store gc` 不会回收 marker 所覆盖的运行闭包。generation 更新时旧 roots 会保留，避免仍在运行的旧入口失去动态加载所需的闭包；清理旧 roots 前应确认没有旧实例运行。

应用与 Shell 在 `~/.sandboxes/chatgpt` 和私有 Nix Store 中共享可写状态，按同一信任域管理。工具链包括 Nix、npins、Rustup、Python、Node.js、Git、容器工具和常用构建调试工具。容器使用 rootless 单 UID 映射与 VFS；没有宿主 subuid/subgid 映射，镜像内多用户属主会折叠到当前用户。使用容器或虚拟机入口会授予该入口策略中列出的额外内核接口。

ChatGPT 图形入口默认请求 `fonts = "system"`，通过应用闭包中的系统字体包和生成的 Fontconfig 配置读取字体。`chatgpt-shell`、容器和 VM 不请求这项权限；未授权的入口只使用内置回退字体。字体文件不会从宿主用户 HOME 目录读取。更改系统字体后，退出并重新启动应用。

## 隔离边界

普通入口保留宿主网络访问，因此可连接本机回环服务。Wayland 和桌面 Portal 是宿主服务接口；Portal 仅代理策略允许的方法，不能据此推断任意文件交付都受逐文件限制。Shell 不连接显示服务，但和应用共享可写 HOME、Store、工具及显式项目授权。Bubblewrap 与 seccomp 限制受管进程的访问，不防御同一宿主 UID 的任意进程或被授权目录内的恶意内容。Nix 单用户配置可由当前用户更改；内层构建默认启用严格 sandbox 并关闭 fallback，具体构建仍应按实际工具链验证。

## 更新与测试

上游版本由 `npins` 管理。更新脚本将安装器视为数据解析；密钥指纹变化须先独立核实。更新前后检查 pin 和静态、构建、VM 测试：

```sh
modules/apps/chatgpt/update.sh --dry-run
modules/apps/chatgpt/update.sh
npins -d modules/apps/chatgpt/npins verify chatgpt
nix-instantiate --eval --strict tests/chatgpt.nix -A static
nix-build tests/chatgpt.nix -A package --no-out-link
nix-build tests/chatgpt.nix -A vm --no-out-link
```
