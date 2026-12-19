# 自定义跨用户存储管理模块 (desktop.storage)

本模块旨在为 NixOS 桌面环境提供开箱即用的跨用户（普通用户与 `root` 用户）自定义路径存储管理。

由于桌面应用默认在 Bubblewrap 沙箱与 FHS 容器隔离环境中运行，应用的实际家目录指向 `~/.sandboxes/<app>`，各应用与用户之间无法直接共享个人目录中的数据。

`desktop.storage` 模块通过声明式 `systemd-tmpfiles` 与 POSIX ACL，管理系统级跨用户持久化存储路径（默认为 `/data`）。它负责创建目录和配置宿主权限，不会把存储路径自动挂载进应用沙箱；沙箱访问仍由 `desktop.appPolicy.roots` 和各应用的 `entries.<入口>.grants` 显式控制。

## 核心特性

1. **多用户与 Root 共享**：
   - 默认所属组为 `users`（普通用户所在默认组），所有者为 `root`；
   - 默认目录权限模式为 `2775`（启用 `setgid` 标志位），在目录下创建的任何子目录与文件自动继承父目录的 `users` 组；
   - 默认启用 POSIX 继承 ACL（`d:u::rwx,d:g::rwx,d:m::rwx,d:o::r-x`），确保 `root` 或普通用户创建的任何文件/目录均具备同组可读写权限。

2. **沙箱访问由应用策略控制**：
   - 显式注册一个绝对 root，并只把应用需要的子目录挂载给对应入口；
   - 可配置只读共享目录、可写工作目录，以及下载目录到沙箱 `~/Downloads` 的映射；
   - 未授权的应用不会因目录由本模块创建而自动获得访问权限。

## 配置示例

在主机配置中（如 `hosts/home-7950x/configuration.nix`）：

```nix
desktop.storage = {
  enable = true;
  paths = {
    "/data" = {
      user = "root";
      group = "users";
      mode = "2775";
      acl.enable = true;
    };
  };
};
```
