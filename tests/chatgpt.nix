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
      import json
      import shlex

      machine.wait_for_unit("multi-user.target")
      machine.succeed("su - alice -c 'mkdir -p Projects/timing-small; touch secret Projects/timing-small/file'")
      def sandbox(command: str, timing_log=None) -> None:
          invocation = "chatgpt-shell -ec " + shlex.quote(command)
          if timing_log:
              invocation = "APP_LAUNCHER_TIMING=1 " + invocation + " 2>" + shlex.quote(timing_log)
          machine.succeed("su - alice -c " + shlex.quote(invocation))

      cold_timing_log = "/home/alice/startup-timing-cold.log"
      sandbox("test ! -e /home/alice/secret; test ! -S /nix/var/nix/daemon-socket/socket; test ! -e /run/current-system; touch /grants/repo/shared; touch ~/.private", cold_timing_log)
      def timing_fields(path: str):
          output = machine.succeed("cat " + path)
          return next(
              event["fields"]
              for event in (json.loads(line) for line in output.splitlines())
              if event.get("message") == "managed-app-timing"
          )
      cold_timing = timing_fields(cold_timing_log)
      assert cold_timing["bootstrap_mode"] == "executed", cold_timing
      def timing_number(fields, field: str) -> int:
          return int(fields[field])
      stage_fields = [
          "tree_scans",
          "transfer_forward_us",
          "authorization_us",
          "bootstrap_us",
          "bubblewrap_prepare_spawn_us",
      ]
      cold_tree_entries = timing_number(cold_timing, "tree_entries")
      assert cold_tree_entries >= 2
      for field in ["enabled_entries"] + stage_fields:
          assert timing_number(cold_timing, field) >= 0
      print("cold startup metrics: " + str(cold_timing))
      marker = "/home/alice/.sandboxes/chatgpt-nix/bootstrap-generation"
      expected_generation = "${cfg.package.plans.shell.bootstrap.generation}"
      machine.succeed("test \"$(cat " + marker + ")\" = " + expected_generation)
      first_marker_mtime = machine.succeed("stat -c %Y " + marker).strip()
      machine.succeed("su - alice -c 'for index in $(seq 1 64); do touch Projects/timing-large-$index; done'")
      machine.sleep(1)
      warm_timing_log = "/home/alice/startup-timing-warm.log"
      sandbox("true", warm_timing_log)
      warm_timing = timing_fields(warm_timing_log)
      assert warm_timing["bootstrap_mode"] == "warm", warm_timing
      assert timing_number(warm_timing, "enabled_entries") >= 1
      assert timing_number(warm_timing, "tree_entries") > cold_tree_entries
      for field in stage_fields:
          assert timing_number(warm_timing, field) >= 0
      print("warm startup metrics: " + str(warm_timing))
      second_marker_mtime = machine.succeed("stat -c %Y " + marker).strip()
      assert first_marker_mtime == second_marker_mtime
      machine.succeed("test -f /home/alice/Projects/shared && test ! -e /home/alice/.private")
      roots = ${builtins.toJSON cfg.package.plans.shell.bootstrap.roots}
      root_checks = "; ".join("test -e " + shlex.quote(root) for root in roots)
      sandbox("test -f ~/.private; for t in nix python3 node rg rustup curl wget; do command -v $t; done; nix store info; nix store gc; " + root_checks)
      machine.succeed("printf '%064d\\n' 0 > " + marker + "; chmod 600 " + marker)
      machine.succeed("su - alice -c 'chatgpt-shell -ec true' & first=$!; su - alice -c 'chatgpt-shell -ec true' & second=$!; wait \"$first\"; wait \"$second\"")
      machine.succeed("test \"$(cat " + marker + ")\" = " + expected_generation)
      sandbox("test -r \"$FONTCONFIG_FILE\"; test -r \"$(fc-match -f %{file} sans-serif)\"")
      sandbox("node --version; python3 --version; nix --version")
      machine.succeed("cp ${./chatgpt-runtime.sh} /home/alice/Projects/check.sh")
      sandbox("bash /grants/repo/check.sh shell")
      machine.succeed("su - alice -c 'chatgpt-container -ec \"test -c /dev/net/tun && test ! -e /dev/kvm && test ! -e /grants/repo\"'")
      machine.succeed("su - alice -c 'chatgpt-container -ec \"unshare -Urn ip tuntap add dev test0 mode tun\"'")
      machine.succeed("su - alice -c 'chatgpt-container -s container' < ${./chatgpt-runtime.sh}")
      if machine.execute("test -c /dev/kvm")[0] == 0:
          kvm_probe = (
              "test -c /dev/kvm && python3 -c "
              + shlex.quote(
                  "import fcntl, os; "
                  "fd = os.open('/dev/kvm', os.O_RDWR); "
                  "api_version = fcntl.ioctl(fd, 0xAE00, 0); "
                  "assert api_version == 12, api_version; "
                  "print('KVM API version:', api_version); "
                  "os.close(fd)"
              )
              + " && test ! -e /dev/net/tun"
          )
          machine.succeed(
              "su - alice -c "
              + shlex.quote("chatgpt-vm -ec " + shlex.quote(kvm_probe))
          )
      sandbox("cd /nix/store/*-chatgpt-unpacked-*/lib/chatgpt; /lib64/ld-linux-x86-64.so.2 --list ./ChatGPT; resources/node --version; resources/codex --version")
      sandbox("echo private > /tmp/test; nix store add /tmp/test > /grants/repo/store-path")
      machine.succeed('path=$(cat /home/alice/Projects/store-path); test ! -e "$path" && test -f "/home/alice/.sandboxes/chatgpt-nix$path"')
    '';
  };
}
