{
  pkgs ? import <nixpkgs> { config.allowUnfree = true; },
}:
let
  module = ../modules/apps/chatgpt;
  settings = {
    imports = [ module ];
    fonts.packages = [ pkgs.dejavu_fonts ];
    fonts.fontconfig.enable = true;
    fonts.fontconfig.defaultFonts.sansSerif = [ "DejaVu Serif" ];
    desktop.apps.chatgpt = {
      enable = true;
      entries = let grant = {
        purpose = "project"; mode = "rw"; source.home = "Projects"; reason = "VM fixtures";
      }; in {
        app.fonts = "system";
        app.grants.repo = grant;
        shell.grants.repo = grant;
        container.enable = true;
        vm.enable = true;
      };
    };
    system.stateVersion = "25.11";
  };
  eval = import (pkgs.path + "/nixos/lib/eval-config.nix") {
    inherit pkgs;
    modules = [ settings ];
  };
  cfg = eval.config.desktop.apps.chatgpt;
in
{
  static =
    assert cfg.enable;
    assert eval.config.fonts.fontconfig.defaultFonts.sansSerif == [ "DejaVu Serif" ];
    assert builtins.elem cfg.package eval.config.environment.systemPackages;
    assert cfg.package.plans.shell.run.grants == cfg.package.plans.app.run.grants;
    assert cfg.package.plans.container.run.domain != cfg.package.plans.shell.run.domain;
    assert cfg.package.plans.vm.run.permissions ? kvm;
    assert cfg.package.plans.app.run.permissions.fonts == "system";
    assert !(cfg.package.plans.shell.run.permissions ? fonts);
    assert cfg.package.plans.shell.bootstrap.grants == {};
    cfg.package.drvPath;
  package = cfg.package;
  vm = pkgs.testers.nixosTest {
    name = "chatgpt-private-store";
    nodes.machine = {
      imports = [ settings ];
      users.users.alice = { isNormalUser = true; extraGroups = [ "kvm" ]; };
      boot.kernelModules = [ "tun" ];
      virtualisation.diskSize = 49152;
      virtualisation.memorySize = 4096;
    };
    testScript = ''
      import shlex

      machine.wait_for_unit("multi-user.target")
      machine.succeed("su - alice -c 'mkdir Projects; touch secret'")
      def sandbox(command: str) -> None:
          machine.succeed("su - alice -c " + shlex.quote("chatgpt-shell -ec " + shlex.quote(command)))

      sandbox("test ! -e /home/alice/secret; test ! -S /nix/var/nix/daemon-socket/socket; test ! -e /run/current-system; touch /grants/repo/shared; touch ~/.private")
      machine.succeed("test -f /home/alice/Projects/shared && test ! -e /home/alice/.private")
      sandbox("test -f ~/.private; for t in nix python3 node rg rustup curl wget; do command -v $t; done; nix store info; nix store gc")
      sandbox("test -r \"$FONTCONFIG_FILE\"; test -r \"$(fc-match -f %{file} sans-serif)\"")
      sandbox("node --version; python3 --version; nix --version")
      machine.succeed("cp ${./chatgpt-runtime.sh} /home/alice/Projects/check.sh")
      sandbox("bash /grants/repo/check.sh shell")
      machine.succeed("su - alice -c 'chatgpt-container -ec \"test -c /dev/net/tun && test ! -e /dev/kvm && test ! -e /grants/repo\"'")
      machine.succeed("su - alice -c 'chatgpt-container -ec \"unshare -Urn ip tuntap add dev test0 mode tun\"'")
      machine.succeed("su - alice -c 'chatgpt-container -s container' < ${./chatgpt-runtime.sh}")
      if machine.execute("test -c /dev/kvm")[0] == 0:
          machine.succeed("su - alice -c 'chatgpt-vm -ec \"test -c /dev/kvm && test ! -e /dev/net/tun\"'")
      sandbox("cd /nix/store/*-chatgpt-unpacked-*/lib/chatgpt; /lib64/ld-linux-x86-64.so.2 --list ./ChatGPT; resources/node --version; resources/codex --version")
      sandbox("echo private > /tmp/test; nix store add /tmp/test > /grants/repo/store-path")
      machine.succeed('path=$(cat /home/alice/Projects/store-path); test ! -e "$path" && test -f "/home/alice/.sandboxes/chatgpt-nix$path"')
    '';
  };
}
