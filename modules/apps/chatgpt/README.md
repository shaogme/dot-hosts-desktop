# ChatGPT Desktop

支持 x86_64 Linux 和 Wayland，需允许非自由软件包及非特权用户命名空间。由 apps 自动发现，默认关闭。

```nix
desktop.apps.chatgpt = {
  enable = true;
  # 可选，授予读写权限。目录需已存在，不接受符号链接。
  workspaceDirs = [ "Projects/example" ];
};
```

运行 `chatgpt` 打开桌面应用，`chatgpt-shell` 打开共享其 HOME 和 Store 的 Bash。Shell 不接入显示服务和会话总线。可以用 `chatgpt-shell -c 'nix store gc'` 清理私有 Store。预装 rustup，具体 Rust 工具链按需安装。

| 宿主路径 | 沙箱路径 | 内容 |
|---|---|---|
| `~/.sandboxes/chatgpt` | `/home/chatgpt` | 登录状态、Codex 配置、开发工具缓存 |
| `~/.sandboxes/chatgpt-nix/nix` | `/nix` | 私有 Store、数据库和 GC roots |
| `~/.sandboxes/chatgpt-nix/workspace` | `/workspace` | 默认工作区 |
| `~/Projects/example`（如上授权） | `/workspace/Projects/example` | 与宿主实时共享，删除也会同步 |

桌面应用和 Shell 会将 NixOS 系统级 Fontconfig 配置及其引用的字体复制到私有 Store，沿用系统默认字体和回退规则。修改系统字体并切换配置后，完全退出并重新启动应用即可生效。不会读取宿主用户 HOME 下的字体或配置。系统未提供 Fontconfig 配置时使用内置后备字体。可运行 `chatgpt-shell -c "fc-match sans-serif"` 检查匹配结果。

首次启动额外占用空间随系统字体大小变化，原内置字体配置约为 6.4 GiB（另计镜像和构建产物）。启动器以独立、无网络的 Bubblewrap 进程读取宿主 Store 和构建时生成的闭包注册清单，在内存中重建源数据库。仅从该清单复制本地可信闭包时使用 `--no-check-sigs`。再次启动会复用已有路径。桌面进程只挂载私有 Store，当前版本由 `/nix/var/nix/gcroots/chatgpt` 保留。不要在旧版本仍运行时清理旧闭包。

运行环境复用 Electron FHS 文件树，保留上游 ELF 和相对库搜索路径。启动时在私有 /etc 生成 ld.so.cache。允许网络（包括宿主回环地址），桌面端可访问 Wayland、DRM 渲染节点和通过代理过滤的桌面 Portal。未直通宿主 Nix daemon、SSH Agent、系统总线、输入设备和音频服务。内层单用户 Nix 默认为 `sandbox = true`、`sandbox-fallback = false`。宿主需支持嵌套用户命名空间。单用户可自行覆盖配置，因此仍需审查运行的代码。应用自行下载的运行时不在安装包的 npins 锁定范围内。

## 容器和虚拟机

桌面应用与 Shell 共享这些权限。Bubblewrap 在新用户命名空间内添加 `NET_ADMIN`、`SYS_ADMIN`、`SYS_CHROOT`、`SYS_PTRACE`、`SYS_RESOURCE`、`DAC_READ_SEARCH`、`AUDIT_WRITE`。保留宿主网络连接，能力不授予宿主网络管理权。需要创建 TUN 时可使用独立网络命名空间，例如 `unshare -n ip tuntap add dev test0 mode tun`。该命令退出后临时网络命名空间随之销毁。

通过 `--seccomp 8` 加载构建时由 libseccomp 编译的 [过滤器](./seccomp.c)。默认放行，拒绝模块加载、重启、交换区管理和按文件句柄打开文件等调用。保留 mount、用户命名空间、ptrace 与设备 ioctl。通过只读挂载暴露 cgroup 信息，并在设备存在时映射 `/dev/kvm` 和 `/dev/net/tun`。设备访问仍受宿主权限约束，使用 KVM 的账号通常需要加入 kvm 组。以上权限扩大了应用和子进程可访问的内核接口。

Podman 使用 rootless 单 UID 映射、crun 和 VFS。未映射宿主 subuid/subgid，Podman 可能提示缺少这些文件。为兼容多属主镜像，VFS 将文件属主合并为同一用户。依赖多用户权限分离的镜像可能无法正常工作。使用完整镜像名，默认沿用 Nixpkgs 的 Skopeo 策略，不强制验证镜像签名。容器存储位于私有 HOME 的 `.local/share/containers/vfs`。nix-direnv 通过私有 direnv 配置自动加载。

## 更新和测试

```sh
modules/apps/chatgpt/update.sh --dry-run
modules/apps/chatgpt/update.sh
npins -d modules/apps/chatgpt/npins verify chatgpt
nix-instantiate --eval --strict tests/chatgpt.nix -A static
nix-build tests/chatgpt.nix -A package --no-out-link
nix-build tests/chatgpt.nix -A vm --no-out-link
```

更新脚本只解析安装器中的候选版本。发生密钥轮换时需独立核实新指纹。冻结的 URL pin 仅在签名与签名索引中的 SHA-256 均通过验证后替换。
