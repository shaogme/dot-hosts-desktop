{
  pkgs ? import <nixpkgs> { config.allowUnfree = true; },
}:
let
  inherit (pkgs) lib;
  busProxy = import ../modules/apps/lib/xdg-dbus-proxy.nix { inherit pkgs; };
  activationPolicies = import ./activation-policies.nix { inherit pkgs; };
  trayProbePython = pkgs.python3.withPackages (pythonPackages: [ pythonPackages.dbus-next ]);
  hostChooser = pkgs.writeShellScriptBin "app-host-chooser" ''
    set -eu
    state="$XDG_RUNTIME_DIR/app-host-chooser"
    ${pkgs.coreutils}/bin/mkdir -p "$state"
    if [ "''${1-}" = "--confirm-export" ]; then
      [ "$#" = 5 ] && [ "$2" = "--source" ] && [ "$4" = "--destination" ] || exit 2
      printf '%s' "$3" > "$state/confirmed-source"
      printf '%s' "$5" > "$state/confirmed-destination"
      [ "$(<"$state/confirm")" = yes ]
      exit
    fi
    mode=""
    result_file=""
    while [ "$#" -gt 0 ]; do
      case "$1" in
        --mode) mode="$2"; shift 2 ;;
        --initial-path) printf '%s' "$2" > "$state/initial-path"; shift 2 ;;
        --result-file) result_file="$2"; shift 2 ;;
        *) exit 2 ;;
      esac
    done
    case "$mode" in
      file) selected="$(<"$state/file")" ;;
      directory) selected="$(<"$state/directory")" ;;
      *) exit 2 ;;
    esac
    printf '%s\n' "$selected" > "$result_file"
  '';
  niriMock = pkgs.writeShellScriptBin "niri" ''
    test_windows=/tmp/niri-windows.json
    test_log=/tmp/niri-focus.log
    if [ ! -f "$test_windows" ]; then exit 1; fi
    if [ "$1" = msg ] && [ "$2" = --json ] && [ "$3" = windows ]; then
      ${pkgs.coreutils}/bin/cat "$test_windows"
      exit 0
    fi
    if [ "$1" = msg ] && [ "$2" = action ] && [ "$3" = focus-window ] && [ "$4" = --id ]; then
      target="$5"
      printf '%s\n' "$target" >> "$test_log"
      ${pkgs.python3}/bin/python3 - "$test_windows" "$target" <<'PY'
    import json
    import pathlib
    import sys
    path = pathlib.Path(sys.argv[1])
    focused_id = int(sys.argv[2])
    windows = json.loads(path.read_text())
    for window in windows:
        window["is_focused"] = window["id"] == focused_id
    path.write_text(json.dumps(windows))
    PY
      exit 0
    fi
    exit 2
  '';
  buildProbe =
    id: settings: package:
    let
      test = pkgs.writeShellScript "${id}-probe" ''
        set -eu
        export FC_LIST=${pkgs.fontconfig}/bin/fc-list
        ${lib.optionalString (id == "onlyoffice" || id == "peazip" || id == "vscode") ''
          if [ "''${1-}" = fcitx-runtime ]; then
            test "''${GTK_IM_MODULE-}" = fcitx
            test -f "$GTK_IM_MODULE_FILE"
            grep -F 'im-fcitx5.so' "$GTK_IM_MODULE_FILE"
            ${
              if id == "onlyoffice" then
                ''
                  test "$QT_PLUGIN_PATH" = "/usr/${pkgs.qt5.qtbase.qtPluginPrefix}"
                  test -f "$QT_PLUGIN_PATH/platforminputcontexts/libfcitx5platforminputcontextplugin.so"
                ''
              else if id == "peazip" then
                ''
                  test "$QT_PLUGIN_PATH" = "/usr/${pkgs.qt6.qtbase.qtPluginPrefix}"
                  test -f "$QT_PLUGIN_PATH/platforminputcontexts/libfcitx5platforminputcontextplugin.so"
                ''
              else
                ''
                  test -z "''${QT_PLUGIN_PATH-}"
                ''
            }
            printf '%s\n' '${id}: fcitx runtime paths are correct'
            exit 0
          fi
        ''}
        ${lib.optionalString (id == "v2rayn") ''
          if [ "''${1-}" = tray ]; then
            ${trayProbePython}/bin/python3 ${./status-notifier-app-probe.py}
            exit 0
          fi
          if [ "''${1-}" = tray-event ]; then
            case "''${2-}" in
              unique|pid-id) ;;
              *) exit 2 ;;
            esac
            case "''${3-}" in
              Event|EventGroup) ;;
              *) exit 2 ;;
            esac
            exec ${trayProbePython}/bin/python3 ${./status-notifier-app-probe.py} "event-$2-$3"
          fi
          if [ "''${1-}" = tray-signal ]; then
            case "''${2-}" in
              unique|pid-id) ;;
              *) exit 2 ;;
            esac
            exec ${trayProbePython}/bin/python3 ${./status-notifier-app-probe.py} "signal-$2"
          fi
          if [ "''${1-}" = bus-activation-denied ]; then
            ${trayProbePython}/bin/python3 ${./bus-start-service-probe.py} org.kde.StatusNotifierWatcher
            exit 0
          fi
        ''}
        ${lib.optionalString (id == "clash-verge") ''
          case "''${1-}" in
            portal-settings) exec ${trayProbePython}/bin/python3 ${./portal-settings-probe.py} ;;
            filechooser) exec ${trayProbePython}/bin/python3 ${./apps-filechooser-probe.py} ;;
            filechooser-*) exec ${trayProbePython}/bin/python3 ${./apps-filechooser-probe.py} "''${1#filechooser-}" ;;
            portal-uri) exec xdg-open "mailto:portal-probe@example.invalid" ;;
            portal-file) exec xdg-open "$HOME/portal-source" ;;
            portal-help) exec xdg-open --help ;;
            portal-empty) exec xdg-open ;;
            portal-separator-empty) exec xdg-open -- ;;
            portal-localhost) exec xdg-open "file://localhost/home/app/portal-source" ;;
            portal-directory) exec xdg-open "$HOME/portal-directory" ;;
            portal-stop) exec xdg-open "mailto:first-error-probe@example.invalid" "file://remote/tmp/file" "mailto:should-not-open@example.invalid" ;;
            default-open-path) exec xdg-open "$HOME/portal-source" ;;
            default-open-directory) exec xdg-open "$HOME/portal-directory" ;;
            default-open-file-uri) exec xdg-open "file://localhost/home/app/portal-source" ;;
            default-open-mixed) exec xdg-open "mailto:local-default-probe@example.invalid" "$HOME/portal-source" ;;
            default-open-invalid) exec xdg-open "file://remote/tmp/file" ;;
            default-open-fifo) exec xdg-open "$HOME/portal-fifo" ;;
            default-open-tty) exec /run/app-bin/managed-fm-default-open /grants/input ;;
            /tmp/import/*|/tmp/app-import-inbox/*) cat "$1" > "$HOME/portal-received"; exit 0 ;;
          esac
        ''}
        ${lib.optionalString (id == "peazip") ''
          case "''${1-}" in
            filechooser) exec ${trayProbePython}/bin/python3 ${./apps-filechooser-probe.py} full ;;
            filechooser-*) exec ${trayProbePython}/bin/python3 ${./apps-filechooser-probe.py} "''${1#filechooser-}" ;;
          esac
        ''}
        ${lib.optionalString (id == "firefox" || id == "firefox-developer-edition") ''
          if [ "''${1-}" = hold ]; then
            touch "$HOME/log-probe-ready"
            while [ ! -e "$HOME/log-probe-release" ]; do sleep .05; done
            printf '%s\n' 'managed-app primary hold probe'
            exit 0
          fi
        ''}
        ${lib.optionalString (id == "telegram-desktop") ''
          case "''${1-}" in
            /tmp/import/*|/tmp/app-import-inbox/*) cat "$1" > "$HOME/portal-received"; exit 0 ;;
          esac
        ''}
        if [ "''${1-}" = log-probe ]; then
          printf '%s\n' 'managed-app stdout probe'
          printf '%s\n' 'managed-app stderr probe' >&2
          exit 0
        fi
        ${pkgs.python3}/bin/python3 -I ${./apps-probe.py} ${id} "$@"
        ${lib.optionalString (id == "peazip") ''
          echo compressed >sample
          7zz a /tmp/archive.zip sample
          7zz x /tmp/archive.zip -o/grants/out
        ''}
        ${lib.optionalString (id == "v2rayn") ''
          if [ "$1" = forward ]; then
            exec ${package.unpacked}/opt/v2rayN/bin/xray/xray run -c "$HOME/core.json"
          fi
        ''}
        ${lib.optionalString (id == "clash-verge") ''
          if [ "$1" = forward ]; then
            exec ${package.unpacked}/bin/verge-mihomo -d "$HOME" -f "$HOME/core.json"
          fi
        ''}
      '';
    in
    (import ../modules/apps/lib/managed.nix {
      inherit pkgs lib id;
      inherit (package) fhs;
      inherit settings;
      qtMajor = package.passthru.qtMajor;
      command = _: [ (toString test) ];
      cwd = "/home/app";
      chooser = hostChooser;
    }).launcher;
  probe =
    id: entries: extraSettings:
    let
      settings = {
        inherit entries;
        bypassGid = 1992;
        niriPackage = niriMock;
        roots.disk = "/mnt/disk";
        devices.disk = "254:99";
      }
      // extraSettings;
      package = import (../modules/apps + "/${id}/package.nix") { inherit pkgs settings; };
    in
    buildProbe id settings package;
  backendProbe = pkgs.writeShellScriptBin "fm-probe" ''
    set -eu
    test -t 0 && test -t 1 && test -t 2
    case ":$PATH:" in *:/run/app-bin:*) ;; *) exit 1 ;; esac
    case ":$PATH:" in *:/run/app-tools:*) ;; *) exit 1 ;; esac
    test -f "$FM_PROBE_CONFIG"
    config_text="$(<"$FM_PROBE_CONFIG")"
    {
      echo tty-stdin
      echo tty-stdout
      echo tty-stderr
      if test -x /run/app-bin/xdg-open; then
        case "$config_text" in *xdg-open*) ;; *) exit 1 ;; esac
        echo portal=yes
      else
        test ! -e /run/app-bin/xdg-open
        case "$config_text" in *xdg-open*) exit 1 ;; esac
        echo portal=no
      fi
      for argument in "$@"; do echo "arg=$argument"; done
      test "$(cat "$1")" = fixture
    } > "$HOME/file-manager-result"
    printf '%s\n' 'managed-app tty stdout probe'
    printf '%s\n' 'managed-app tty stderr probe' >&2
  '';
  backendProbeConfig =
    portalOpen:
    pkgs.runCommand "file-manager-vm-config" { } ''
      mkdir -p "$out"
      if ${if portalOpen then "true" else "false"}; then
        printf '%s\n' 'open = "xdg-open %s1"' > "$out/probe.toml"
      else
        printf '%s\n' 'edit = "hx %s"' > "$out/probe.toml"
      fi
    '';
  defaultOpenTerminalProbe = pkgs.writeShellScriptBin "default-open-terminal-probe" ''
    set -eu
    {
      echo terminal-launch
      for argument in "$@"; do echo "terminal-arg=$argument"; done
    } >> "$FM_DEFAULT_OPEN_LOG"
  '';
  chooserYaziProbe = pkgs.writeShellScriptBin "yazi" ''
    exec ${pkgs.python3}/bin/python3 - "$@" <<'PY'
    import fcntl
    import os
    import signal
    import subprocess
    import struct
    import sys
    import termios
    import time

    arguments = sys.argv[1:]
    chooser_file = next((arg.split("=", 1)[1] for arg in arguments if arg.startswith("--chooser-file=")), None)
    cwd_file = next((arg.split("=", 1)[1] for arg in arguments if arg.startswith("--cwd-file=")), None)
    paths = [arg for arg in arguments if not arg.startswith("--")]
    if chooser_file is None or len(paths) != 1:
        raise SystemExit("invalid Yazi chooser arguments")
    mode = os.environ.get("MANAGED_FILECHOOSER_MODE", "open")
    multiple = os.environ.get("MANAGED_FILECHOOSER_MULTIPLE") == "1"
    initial_path = paths[0]
    result_file = chooser_file
    with open(os.path.join(os.environ["HOME"], "filechooser-mountinfo"), "wb") as output:
        output.write(open("/proc/self/mountinfo", "rb").read())
    runtime_report = os.path.join(os.environ["HOME"], "filechooser-runtime-report")
    with open(runtime_report, "w", encoding="utf-8") as output:
        output.write(
            f"tools={int(os.access('/run/app-tools/yazi', os.X_OK))} "
            f"config={int(os.path.isfile('/run/yazi/yazi/yazi.toml'))}\n"
        )
    namespace_report = " ".join(
        f"{name}={os.readlink(f'/proc/self/ns/{name}')}"
        for name in ("user", "mnt", "pid", "ipc", "uts", "net")
    )
    with open(os.path.join(os.environ["HOME"], "filechooser-yazi-namespaces"), "a", encoding="utf-8") as output:
        output.write(namespace_report + "\n")
    tty_descriptor = os.open("/dev/tty", os.O_RDONLY | os.O_CLOEXEC)
    # The generated shell script feeds this probe over stdin; give the Yazi probe the PTY instead.
    os.dup2(tty_descriptor, 0)
    tty_session = struct.unpack("i", fcntl.ioctl(tty_descriptor, 0x5429, struct.pack("i", 0)))[0]
    foreground_group = os.tcgetpgrp(tty_descriptor)
    descriptors = [os.readlink(f"/proc/self/fd/{descriptor}") for descriptor in range(4)]
    session = os.getsid(0)
    process_group = os.getpgrp()
    if not os.isatty(0) or not os.isatty(1) or not os.isatty(2) or tty_session != session or foreground_group != process_group:
        raise SystemExit(
            f"chooser controlling terminal mismatch: pid={os.getpid()} stdio={os.isatty(0)} "
            f"stdout={os.isatty(1)} stderr={os.isatty(2)} tty={os.isatty(tty_descriptor)} "
            f"tty_session={tty_session} session={session} "
            f"foreground_group={foreground_group} process_group={process_group} "
            f"fds={descriptors}"
        )
    with open(os.path.join(os.environ["HOME"], "filechooser-tty-report"), "a", encoding="utf-8") as output:
        output.write(f"ctty=ok session={tty_session} foreground={foreground_group}\n")
    print("managed chooser tty-probe", flush=True)
    if initial_path in ("/home/app/yazi-keys", "/home/app/yazi-mouse", "/home/app/yazi-cancel"):
        raise SystemExit(subprocess.run(
            ["/run/app-tools/yazi", *arguments], check=False
        ).returncode)
    if initial_path in (
        "/home/app/filechooser-latency-under-cap",
        "/home/app/filechooser-latency-at-cap",
    ):
        import threading
        import tty

        record_path = os.path.join(os.environ["HOME"], "filechooser-latency-record")
        stop = threading.Event()
        original_terminal = termios.tcgetattr(0)
        tty.setraw(0)
        with open(record_path, "w", encoding="utf-8", buffering=1) as output:
            output.write("ready\n")

            def redraw():
                screen = b"\x1b[HPTY_LATENCY_FLOOD " + b"chooser redraw " * 256 + b"\n"
                while not stop.is_set():
                    try:
                        os.write(1, screen)
                    except OSError:
                        return

            threading.Thread(target=redraw, daemon=True).start()
            pending = bytearray()
            while True:
                pending.extend(os.read(0, 8192))
                while b"\n" in pending:
                    line, _, remaining = pending.partition(b"\n")
                    pending[:] = remaining
                    if line == b"stop":
                        stop.set()
                        with open(result_file, "w", encoding="utf-8") as result:
                            result.write(os.path.join(os.environ["HOME"], "portal-source") + "\n")
                        termios.tcsetattr(0, termios.TCSANOW, original_terminal)
                        raise SystemExit(0)
                    sequence, _sent = line.split(b" ", 1)
                    output.write(f"{sequence.decode()} {time.monotonic_ns()}\n")
    if initial_path == "/home/app/filechooser-resize":
        import tty
        original_terminal = termios.tcgetattr(0)
        tty.setraw(0)
        resized = [False]

        def receive_resize(_number, _frame):
            resized[0] = True

        signal.signal(signal.SIGWINCH, receive_resize)
        try:
            deadline = time.monotonic() + 4
            while not resized[0] and time.monotonic() < deadline:
                time.sleep(0.02)
            if not resized[0]:
                raise SystemExit("chooser did not receive terminal resize")
            selected = [os.path.join(os.environ["HOME"], "portal-source")]
            with open(result_file, "w", encoding="utf-8") as output:
                output.write("".join(path + "\n" for path in selected))
        finally:
            termios.tcsetattr(0, termios.TCSANOW, original_terminal)
        raise SystemExit(0)
    if initial_path == "/home/app/filechooser-interrupt":
        import tty
        original_terminal = termios.tcgetattr(0)
        tty.setraw(0)
        try:
            while True:
                time.sleep(30)
        finally:
            termios.tcsetattr(0, termios.TCSANOW, original_terminal)
    if initial_path == "/home/app/filechooser-cancel":
        raise SystemExit(1)
    if initial_path == "/home/app/filechooser-replace":
        os.unlink(result_file)
        os.symlink(os.path.join(os.environ["HOME"], "portal-source"), result_file)
        raise SystemExit(0)
    if initial_path == "/home/app/filechooser-oversize":
        with open(result_file, "wb") as output:
            output.write(b"x" * 1048577)
        raise SystemExit(0)
    if initial_path == "/home/app/filechooser-unsafe-result-mode":
        os.chmod(result_file, 0o644)
        raise SystemExit(0)
    if initial_path == "/home/app/filechooser-outside":
        selected = ["/tmp/chooser-outside"]
    elif initial_path == "/home/app/filechooser-symlink":
        selected = [os.path.join(os.environ["HOME"], "portal-symlink")]
    elif initial_path == "/home/app/filechooser-coding-grant":
        selected = ["/grants/coding/a"]
    elif initial_path == "/home/app/filechooser-coding-directory":
        selected = ["/grants/coding"]
    elif initial_path == "/home/app/filechooser-coding-multiple":
        selected = ["/grants/coding/a", "/home/app/Chooser target/readme.txt"]
    elif initial_path == "/home/app/filechooser-home-target":
        selected = ["/home/app/Chooser target/readme.txt"]
    elif mode == "save" and initial_path == "/home/app/filechooser-home-target-save":
        selected = ["/home/app/Chooser target/saved.txt"]
    elif mode == "save" and initial_path == "/grants/input":
        selected = ["/grants/input"]
    elif mode == "open" and multiple:
        selected = [os.path.join(os.environ["HOME"], "portal-source"), "/grants/input"]
    elif mode == "open":
        selected = [os.path.join(os.environ["HOME"], "portal-source")]
    elif mode == "directory":
        selected = [os.path.join(os.environ["HOME"], "portal-directory")]
    elif mode == "save":
        selected = [os.path.join(os.environ["HOME"], "portal-save-target")]
    else:
        raise SystemExit(2)
    if mode == "directory" and cwd_file is not None:
        with open(cwd_file, "w", encoding="utf-8") as output:
            output.write("".join(path + "\n" for path in selected))
    else:
        with open(result_file, "w", encoding="utf-8") as output:
            output.write("".join(path + "\n" for path in selected))
    PY
  '';
  yaziProbeConfig = pkgs.runCommand "yazi-vm-config" { } ''
    mkdir -p "$out/yazi"
    printf '%s\n' '[[manager.prepend_keymap]]' > "$out/yazi/yazi.toml"
  '';
  fileManagerProbe =
    probe "clash-verge"
      {
        app.fileManager = "probe";
        app.grants.input = {
          purpose = "import";
          mode = "ro";
          source.home = "File manager input/document.txt";
          reason = "File manager VM test";
        };
      }
      {
        fileManagers.probe = {
          command = [ "${backendProbe}/bin/fm-probe" ];
          executableName = "managed-fm";
          runtimePackages = [ pkgs.coreutils ];
          configMountsFor = portalOpen: [
            {
              source = backendProbeConfig portalOpen;
              target = "/run/probe-config";
            }
          ];
          environment.FM_PROBE_CONFIG = "/run/probe-config/probe.toml";
        };
      };
  portalFileManagerProbe =
    probe "clash-verge"
      {
        app.fileManager = "probe";
        app.xdgOpen = "host";
        app.grants.input = {
          purpose = "import";
          mode = "ro";
          source.home = "File manager input/document.txt";
          reason = "File manager VM test";
        };
      }
      {
        fileManagers.probe = {
          command = [ "${backendProbe}/bin/fm-probe" ];
          executableName = "managed-fm";
          runtimePackages = [ pkgs.coreutils ];
          configMountsFor = portalOpen: [
            {
              source = backendProbeConfig portalOpen;
              target = "/run/probe-config";
            }
          ];
          environment.FM_PROBE_CONFIG = "/run/probe-config/probe.toml";
        };
      };
  localDefaultOpenProbe =
    probe "clash-verge"
      {
        app.fileManager = "probe";
        app.xdgOpen = "host";
        app.grants.input = {
          purpose = "import";
          mode = "ro";
          source.home = "File manager input/document.txt";
          reason = "Local default opener VM test";
        };
      }
      {
        fileManagers.probe = {
          command = [ "${backendProbe}/bin/fm-probe" ];
          executableName = "managed-fm";
          runtimePackages = [ pkgs.coreutils ];
          configMountsFor = portalOpen: [
            {
              source = backendProbeConfig portalOpen;
              target = "/run/probe-config";
            }
          ];
          environment = {
            FM_PROBE_CONFIG = "/run/probe-config/probe.toml";
            FM_DEFAULT_OPEN_LOG = "/home/app/default-open.log";
          };
          defaultOpen = {
            desktopName = "Probe file manager";
            icon = "system-file-manager";
            mimeTypes = "all-regular-files-and-directories";
            command = [
              "${defaultOpenTerminalProbe}/bin/default-open-terminal-probe"
              "-e"
              "${backendProbe}/bin/fm-probe"
            ];
          };
        };
      };
  v = probe "v2rayn" { app.route = "bypass"; } { };
  vTray = probe "v2rayn" {
    app.route = "bypass";
    app.tray = "status-notifier";
  } { };
  c = probe "clash-verge" { app.route = "bypass"; } { };
  activation = probe "clash-verge" { app.route = "bypass"; } { niriPackage = niriMock; };
  editor = probe "vscode" {
    app.grants.repo = {
      purpose = "project";
      mode = "rw";
      source.home = "开发 工作";
      reason = "VM test";
    };
  } { };
  portalApp = probe "clash-verge" { app.xdgOpen = "host"; } { };
  portalSettingsProbe = probe "clash-verge" { app.portal = "desktop"; } { };
  fileChooserProbeSettings = {
    app.fileManager = null;
    app.fileChooser = "desktop";
    app.grants.input = {
      purpose = "import";
      mode = "ro";
      source.home = "Chooser input.txt";
      reason = "FileChooser VM test";
    };
  };
  rioProbeConfig = pkgs.runCommand "rio-vm-config" { } ''
    mkdir -p "$out/themes"
    printf '%s\n' 'theme = "apps-vm-probe"' > "$out/config.toml"
    printf '%s\n' '[colors]' 'background = "#123456"' > "$out/themes/apps-vm-probe.toml"
  '';
  chooserTerminalProbe = pkgs.writeShellScriptBin "terminal" ''
    exec ${pkgs.python3}/bin/python3 ${./apps-vm-chooser-terminal.py} "$@"
  '';
  fileChooserLauncher = pkgs.writeShellScript "apps-vm-filechooser-launcher" ''
    export XDG_CONFIG_HOME=/run
    exec /run/app-bin/terminal --app-id=termfilechooser --title-placeholder=termfilechooser -e /run/app-bin/yazi "$@"
  '';
  fileChooserProbeBackend = {
    managedFileChooserBackend = "probe";
    managedFileChooserBackends.probe = {
      capabilities = {
        multiple = true;
        directory = true;
        save = true;
        initialDirectory = true;
      };
      launcher = fileChooserLauncher;
      terminalExecutable = "${chooserTerminalProbe}/bin/terminal";
      rootPaths = [
        chooserTerminalProbe
        rioProbeConfig
      ];
      configMounts = [
        {
          source = rioProbeConfig;
          target = "/run/rio";
        }
      ];
    };
    fileManagers.probe = {
      command = [ "${chooserYaziProbe}/bin/yazi" ];
      executableName = "yazi";
      runtimePackages = [
        pkgs.coreutils
        pkgs.yazi
      ];
      configMountsFor = _: [
        {
          source = yaziProbeConfig;
          target = "/run/yazi";
        }
      ];
      environment = {
        TERM = "xterm-256color";
        XDG_CONFIG_HOME = "/run";
      };
    };
  };
  fileChooserProbe = probe "clash-verge" fileChooserProbeSettings fileChooserProbeBackend;
  fileChooserNoLogProbe = probe "clash-verge" (lib.recursiveUpdate fileChooserProbeSettings {
    app.logging.enable = false;
  }) fileChooserProbeBackend;
  fileChooserNamespaceProbeSettings = {
    app.fileManager = null;
    app.fileChooser = "desktop";
    app.grants.coding = {
      purpose = "output";
      mode = "rw";
      source.root = "coding";
      source.relative = "coding";
      reason = "FileChooser caller path VM test";
    };
    app.grants."home-target" = {
      purpose = "output";
      mode = "rw";
      source.home = "Chooser target";
      target.home = "Chooser target";
      reason = "FileChooser HOME target VM test";
    };
  };
  fileChooserNamespaceProbe = probe "peazip" fileChooserNamespaceProbeSettings (
    fileChooserProbeBackend // { roots.coding = "/data"; }
  );
  chooserPortal = import ../modules/portal/termfilechooser/package.nix {
    inherit pkgs lib;
  };
  fallbackChooser = pkgs.writeShellScriptBin "filechooser-fallback-probe" ''
    printf '%s\n' "$@" > "$FILECHOOSER_FALLBACK_LOG"
  '';
  managedChooserCli = pkgs.rustPlatform.buildRustPackage {
    pname = "managed-filechooser-cli-test";
    version = "0.1.0";
    src = ../rust;
    cargoLock.lockFile = ../rust/Cargo.lock;
    cargoBuildFlags = [
      "-p"
      "managed-filechooser"
      "--bin"
      "managed-filechooser-dispatcher"
    ];
    doCheck = false;
    installPhase = ''
      install -Dm755 target/${pkgs.stdenv.hostPlatform.rust.rustcTarget}/release/managed-filechooser-dispatcher "$out/bin/managed-filechooser"
    '';
  };
  fileChooserDispatcherConfig = pkgs.writeText "apps-vm-managed-filechooser.json" (
    builtins.toJSON {
      version = 4;
      resultPathNamespace = "caller-sandbox";
      fallbackCommand = [
        "${fallbackChooser}/bin/filechooser-fallback-probe"
        "--configured-option"
        "option-value"
      ];
      capabilities = {
        multiple = true;
        directory = true;
        save = true;
        initialDirectory = true;
      };
      registry = {
        "managed-app-filechooser-clash-verge-app" = {
          appId = "clash-verge";
          entry = "app";
          domain = "clash-verge";
          home = "/home/app";
          grants = [
            {
              internal = "/grants/input";
              base = "HOME";
              path = "Chooser input.txt";
              mode = "ro";
              kind = "file";
            }
          ];
        };
        "managed-app-filechooser-peazip-app" = {
          appId = "peazip";
          entry = "app";
          domain = "peazip";
          home = "/home/app";
          grants = [
            {
              internal = "/grants/coding";
              base = "/data";
              path = "coding";
              mode = "rw";
              kind = "directory";
            }
            {
              internal = "/home/app/Chooser target";
              base = "HOME";
              path = "Chooser target";
              mode = "rw";
              kind = "directory";
            }
          ];
        };
      };
    }
  );
  fileChooserCapabilityConfig = pkgs.writeText "apps-vm-managed-filechooser-capabilities.json" (
    builtins.toJSON {
      version = 4;
      resultPathNamespace = "caller-sandbox";
      fallbackCommand = null;
      capabilities = {
        multiple = false;
        directory = false;
        save = false;
        initialDirectory = false;
      };
      registry = { };
    }
  );
  chooserDaemon = pkgs.writeShellScript "apps-vm-chooser-daemon" ''
    export TERMFILECHOOSER_MANAGED_CONFIG=${fileChooserDispatcherConfig}
    export XDG_CONFIG_HOME="$XDG_RUNTIME_DIR/chooser-config"
    ${pkgs.coreutils}/bin/mkdir -p "$XDG_CONFIG_HOME/termfilechooser-rs"
    ${pkgs.coreutils}/bin/cp ${chooserPortal}/share/termfilechooser-rs/config.toml.example "$XDG_CONFIG_HOME/termfilechooser-rs/config.toml"
    exec ${chooserPortal}/bin/termfilechooser-daemon
  '';
  loggingDisabledProbe = probe "clash-verge" { app.logging.enable = false; } { };
  textLoggingProbe = probe "clash-verge" {
    app.logging.level = "debug";
    app.logging.format = "text";
  } { };
  firefoxLogProbe = probe "firefox" {
    app.xdgOpen = "host";
  } { };
  firefoxDeveloperLogProbe = probe "firefox-developer-edition" {
    app.xdgOpen = "host";
  } { };
  file = probe "clash-verge" {
    app.grants.input = {
      purpose = "import";
      mode = "ro";
      source.home = "单个 文件";
      reason = "VM test";
    };
  } { };
  disk = probe "vscode" {
    app.grants.repo = {
      purpose = "project";
      mode = "rw";
      source = {
        root = "disk";
        relative = "dev";
      };
      reason = "detached disk";
    };
  } { };
  archive = probe "peazip" {
    app.grants.out = {
      purpose = "output";
      mode = "rw";
      source.home = "Output";
      reason = "extract";
    };
  } { };
  office = probe "onlyoffice" {
    app.inputMethod = "fcitx-ibus";
    app.fonts = "system";
    app.grants.work = {
      purpose = "work";
      mode = "rw";
      source.home = "Work";
      reason = "save";
    };
  } { fontPackages = [ pkgs.noto-fonts-cjk-serif ]; };
  onlyofficeFcitx = probe "onlyoffice" { app.inputMethod = "fcitx"; } { };
  peazipFcitx = probe "peazip" { app.inputMethod = "fcitx"; } { };
  vscodeFcitx = probe "vscode" { app.inputMethod = "fcitx"; } { };
  downloads =
    probe "telegram-desktop"
      {
        app.xdgOpen = "host";
        app.grants.downloads = {
          purpose = "download";
          mode = "rw";
          target.home = "Downloads";
          source = {
            root = "data";
            relative = "downloads/telegram-desktop";
          };
          reason = "downloads target VM test";
        };
        app.grants.shared = {
          purpose = "shared";
          mode = "ro";
          share = "outgoing-files";
          source = {
            root = "data";
            relative = "files";
          };
          reason = "shared file VM test";
        };
      }
      {
        roots = {
          data = "/data";
        };
        globalActive.other.app = {
          domain = "other-domain";
          grants.peer = {
            base = "/data";
            path = "files";
            kind = "directory";
            device = null;
            mode = "ro";
            purpose = "shared";
            reason = "VM conflict fixture";
            target.home = null;
            share = "outgoing-files";
          };
        };
      };
  wechatWaylandSettings = {
    entries.app.inputMethod = "wayland-text-v3";
    bypassGid = 1992;
    niriPackage = niriMock;
    roots.disk = "/mnt/disk";
    devices.disk = "254:99";
  };
  wechatPackage = import ../modules/apps/wechat/package.nix {
    inherit pkgs;
    settings = wechatWaylandSettings;
  };
  wechatWayland = buildProbe "wechat" wechatWaylandSettings wechatPackage;
  qqWaylandX11 = buildProbe "qq" {
    entries.app.inputMethod = "wayland-text-v3";
    bypassGid = 1992;
    niriPackage = niriMock;
    roots.disk = "/mnt/disk";
    devices.disk = "254:99";
  } { fhs = wechatPackage.fhs; };
  wineTrayProbePython = pkgs.python3.withPackages (pythonPackages: [ pythonPackages.xlib ]);
  overlapping =
    probe "clash-verge"
      {
        app.grants.local = {
          purpose = "import";
          mode = "ro";
          source.home = "Overlap/first";
          reason = "VM test";
        };
      }
      {
        globalActive.other.app = {
          domain = "other-domain";
          grants.remote = {
            base = "HOME";
            path = "Overlap/second";
            kind = "file";
            device = null;
            mode = "rw";
            share = null;
            purpose = "project";
            reason = "VM conflict fixture";
            target.home = null;
          };
        };
      };
  check = pkgs.writeShellScript "test-managed-apps" ''
            set -eux
            grep -F '/bin/app-launcher' "$(readlink -f ${v}/bin/v2rayn)"
            cd "$HOME"
            mkdir -p "$HOME/.config"
            mkdir -p 'File manager input'
            echo fixture >'File manager input/document.txt'
            export DISPLAY=:88 XAUTHORITY=$XDG_RUNTIME_DIR/auth WAYLAND_DISPLAY=wayland-0
            export SSH_AUTH_SOCK=/secret HTTP_PROXY=http://127.0.0.1:1
            xauth add :88 . "$(od -An -N16 -tx1 /dev/urandom|tr -d ' \n')"
            Xvfb :88 -auth "$XAUTHORITY" -screen 0 1280x900x24 >x.log 2>&1 &
            printf '%s\n' 'xwayland enable' 'input * {' '  xkb_layout us' '}' >sway.conf
            rm -f "$XDG_RUNTIME_DIR/wayland-0" "$XDG_RUNTIME_DIR/wayland-0.lock"
            SWAY_RUNTIME_DIR="$XDG_RUNTIME_DIR" WLR_BACKENDS=headless WLR_HEADLESS_OUTPUTS=1 \
              WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman sway --unsupported-gpu -c sway.conf >sway.log 2>&1 &
            for i in {1..100}; do
              if find "$XDG_RUNTIME_DIR" -maxdepth 1 -type s -name 'wayland-*' -print -quit | grep -q . && test -S /tmp/.X11-unix/X88; then break; fi
              sleep .2
            done
            wayland_socket="$(find "$XDG_RUNTIME_DIR" -maxdepth 1 -type s -name 'wayland-*' -print -quit)"
            test -n "$wayland_socket" || { cat sway.log; ps -u "$(id -u)" -o pid,args; exit 1; }
            export WAYLAND_DISPLAY="''${wayland_socket##*/}"
            ${wechatWayland}/bin/wechat wayland
            ${qqWaylandX11}/bin/qq wayland-x11
            ${loggingDisabledProbe}/bin/clash-verge log-probe >log-disabled.stdout 2>log-disabled.stderr
            grep -Fx 'managed-app stdout probe' log-disabled.stdout
            grep -Fx 'managed-app stderr probe' log-disabled.stderr
            test ! -e "$HOME/.local/state/managed-apps/clash-verge/app.log"
            ${v}/bin/v2rayn log-probe >log-probe.stdout 2>log-probe.stderr
            grep -Fx 'managed-app stdout probe' log-probe.stdout
            grep -Fx 'managed-app stderr probe' log-probe.stderr
            for i in {1..50}; do
              if test -f "$HOME/.local/state/managed-apps/v2rayn/app.log"; then break; fi
              sleep .1
            done
            grep -F 'managed-app stdout probe' "$HOME/.local/state/managed-apps/v2rayn/app.log"
            grep -F 'managed-app stderr probe' "$HOME/.local/state/managed-apps/v2rayn/app.log"
            grep -F '"schemaVersion":1' "$HOME/.local/state/managed-apps/v2rayn/app.log"
            grep -F '"component":"launcher"' "$HOME/.local/state/managed-apps/v2rayn/app.log"
            grep -F '"message":"launcher startup"' "$HOME/.local/state/managed-apps/v2rayn/app.log"
            test "$(stat -c '%a' "$HOME/.local/state/managed-apps/v2rayn/app.log")" = 600
            ${textLoggingProbe}/bin/clash-verge log-probe >log-text.stdout 2>log-text.stderr
            grep -F 'managed-app stdout probe' "$HOME/.local/state/managed-apps/clash-verge/app.log"
            grep -F 'component=launcher' "$HOME/.local/state/managed-apps/clash-verge/app.log"
            grep -F 'message=building bubblewrap arguments' "$HOME/.local/state/managed-apps/clash-verge/app.log"
            mkdir Downloads 下载 Work Output Overlap
            mkdir -p "$XDG_RUNTIME_DIR/app-host-chooser" "$HOME/Exports" \
              "$HOME/.sandboxes/telegram-desktop/Export source"
            printf '%s\n' "$HOME/Downloads/marker" >"$XDG_RUNTIME_DIR/app-host-chooser/file"
            printf '%s\n' "$HOME/Exports" >"$XDG_RUNTIME_DIR/app-host-chooser/directory"
            printf '%s\n' yes >"$XDG_RUNTIME_DIR/app-host-chooser/confirm"
            printf '%s\n' 'export fixture' > \
              "$HOME/.sandboxes/telegram-desktop/Export source/Quarterly report.pdf"
            export DBUS_SESSION_BUS_ADDRESS="unix:path=$XDG_RUNTIME_DIR/bus"
            ${trayProbePython}/bin/python3 ${./bus-activation-probe.py} \
              ${busProxy}/bin/xdg-dbus-proxy ${pkgs.dbus}/bin/dbus-daemon ${activationPolicies}
            systemctl --user import-environment XDG_RUNTIME_DIR DBUS_SESSION_BUS_ADDRESS DISPLAY WAYLAND_DISPLAY XAUTHORITY
            if ! script -q -e -c '${fileManagerProbe}/bin/clash-verge-file-manager "$HOME/File manager input/document.txt"' /dev/null >file-manager-launch.log 2>&1; then
              cat file-manager-launch.log
              exit 1
            fi
            grep -Fx 'tty-stdin' .sandboxes/clash-verge/file-manager-result
            grep -Fx 'tty-stdout' .sandboxes/clash-verge/file-manager-result
            grep -Fx 'tty-stderr' .sandboxes/clash-verge/file-manager-result
            grep -Fx 'portal=no' .sandboxes/clash-verge/file-manager-result
            grep -Fx 'arg=/grants/input' .sandboxes/clash-verge/file-manager-result
            grep -F 'managed-app tty stdout probe' file-manager-launch.log
            grep -F 'managed-app tty stderr probe' file-manager-launch.log
            if grep -aF 'managed-app tty stdout probe' "$HOME/.local/state/managed-apps/clash-verge/app.log"; then exit 1; fi
            if grep -aF 'managed-app tty stderr probe' "$HOME/.local/state/managed-apps/clash-verge/app.log"; then exit 1; fi
            if ! script -q -e -c '${portalFileManagerProbe}/bin/clash-verge-file-manager "$HOME/File manager input/document.txt"' /dev/null >file-manager-portal-launch.log 2>&1; then
              cat file-manager-portal-launch.log
              exit 1
            fi
            grep -Fx 'portal=yes' .sandboxes/clash-verge/file-manager-result
            grep -Fx 'arg=/grants/input' .sandboxes/clash-verge/file-manager-result
            mkdir -p "$HOME/.sandboxes/clash-verge"
            echo 'private app file' >"$HOME/.sandboxes/clash-verge/portal-source"
            ln -s portal-source "$HOME/.sandboxes/clash-verge/portal-symlink"
            echo 'chooser grant file' >"$HOME/Chooser input.txt"
            mkdir "$HOME/.sandboxes/clash-verge/portal-directory"
            mkdir -p "$HOME/.sandboxes/clash-verge/yazi-keys" "$HOME/.sandboxes/clash-verge/yazi-mouse"
            printf '%s\n' 'first navigation item' >"$HOME/.sandboxes/clash-verge/yazi-keys/a-navigation.txt"
            printf '%s\n' 'keyboard-target' >"$HOME/.sandboxes/clash-verge/yazi-keys/z-keyboard-target.txt"
            printf '%s\n' 'mouse-target' >"$HOME/.sandboxes/clash-verge/yazi-mouse/mouse-target.txt"
            terminal_report="$HOME/.sandboxes/clash-verge/apps-vm-terminal-report"
            rm -f "$terminal_report"
            ${portalSettingsProbe}/bin/clash-verge portal-settings
            test -e portal.log.ready || { cat portal-mock.log; exit 1; }
            fallback_log="$XDG_RUNTIME_DIR/filechooser-fallback.log"
            FILECHOOSER_FALLBACK_LOG="$fallback_log" env -u TERMCMD \
              ${managedChooserCli}/bin/managed-filechooser --config ${fileChooserDispatcherConfig} -- \
              1 0 0 /home/app /tmp/unused-output 0 ordinary-probe
            printf '%s\n' \
              '--configured-option' \
              'option-value' \
              '1' '0' '0' '/home/app' '/tmp/unused-output' '0' 'ordinary-probe' \
              >"$XDG_RUNTIME_DIR/filechooser-fallback-expected"
            diff -u "$XDG_RUNTIME_DIR/filechooser-fallback-expected" "$fallback_log"
            if ${managedChooserCli}/bin/managed-filechooser --config ${fileChooserDispatcherConfig} -- \
              2 0 0 /home/app /tmp/unused-output 0 ordinary-probe; then
              exit 1
            fi
            if ${managedChooserCli}/bin/managed-filechooser --config ${fileChooserDispatcherConfig} -- \
              1 1 0 /home/app /tmp/unused-output 0 ordinary-probe; then
              exit 1
            fi
            if ${managedChooserCli}/bin/managed-filechooser --config ${fileChooserCapabilityConfig} -- \
              1 0 0 /home/app /tmp/unused-output 0 ordinary-probe; then
              exit 1
            fi
            if ${managedChooserCli}/bin/managed-filechooser --config ${fileChooserDispatcherConfig} -- \
              0 0 0 /home/app /tmp/unused-output 0 managed-app-filechooser-unregistered; then
              exit 1
            fi
            if ${managedChooserCli}/bin/managed-filechooser --config ${fileChooserDispatcherConfig} -- \
              0 0 0 /home/app /tmp/unused-output 0 managed-app-filechooser-clash-verge-app-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa; then
              exit 1
            fi
            ${vTray}/bin/v2rayn bus-activation-denied
            ${portalApp}/bin/clash-verge portal-help >portal-help.log
            grep -Fx 'Usage: xdg-open [--local-handler PATH] URI|FILE [URI|FILE ...]' portal-help.log
            if ${portalApp}/bin/clash-verge portal-empty >portal-empty.log 2>&1; then exit 1; fi
            grep -F 'xdg-open: expected at least one URI or file path' portal-empty.log
            if ${portalApp}/bin/clash-verge portal-separator-empty >portal-separator-empty.log 2>&1; then exit 1; fi
            grep -F 'xdg-open: expected at least one URI or file path' portal-separator-empty.log
            : >"$HOME/.sandboxes/clash-verge/default-open.log"
            ${localDefaultOpenProbe}/bin/clash-verge default-open-path </dev/null >default-open-path.log 2>&1
            grep -Fx 'terminal-launch' "$HOME/.sandboxes/clash-verge/default-open.log"
            grep -Fx 'terminal-arg=-e' "$HOME/.sandboxes/clash-verge/default-open.log"
            grep -Fx 'terminal-arg=/home/app/portal-source' "$HOME/.sandboxes/clash-verge/default-open.log"
            ${localDefaultOpenProbe}/bin/clash-verge default-open-directory </dev/null >default-open-directory.log 2>&1
            grep -Fx 'terminal-arg=/home/app/portal-directory' "$HOME/.sandboxes/clash-verge/default-open.log"
            ${localDefaultOpenProbe}/bin/clash-verge default-open-file-uri </dev/null >default-open-file-uri.log 2>&1
            grep -Fx 'terminal-arg=/home/app/portal-source' "$HOME/.sandboxes/clash-verge/default-open.log"
            ${localDefaultOpenProbe}/bin/clash-verge default-open-mixed </dev/null >default-open-mixed.log 2>&1
            grep -Fx 'URI mailto:local-default-probe@example.invalid' portal.log
            if grep -F 'FILE file:///run/user/1234/doc/xdg-open-test/received.txt' portal.log; then exit 1; fi
            if ${localDefaultOpenProbe}/bin/clash-verge default-open-invalid </dev/null >default-open-invalid.log 2>&1; then exit 1; fi
            mkfifo "$HOME/.sandboxes/clash-verge/portal-fifo"
            if ${localDefaultOpenProbe}/bin/clash-verge default-open-fifo </dev/null >default-open-fifo.log 2>&1; then exit 1; fi
            if ! script -q -e -c '${localDefaultOpenProbe}/bin/clash-verge default-open-tty' /dev/null >default-open-tty.log 2>&1; then
              cat default-open-tty.log
              exit 1
            fi
            grep -Fx 'tty-stdin' .sandboxes/clash-verge/file-manager-result
            grep -Fx 'tty-stdout' .sandboxes/clash-verge/file-manager-result
            grep -Fx 'tty-stderr' .sandboxes/clash-verge/file-manager-result
            grep -Fx 'arg=/grants/input' .sandboxes/clash-verge/file-manager-result
            ${portalApp}/bin/clash-verge portal-uri
            grep -Fx 'URI mailto:portal-probe@example.invalid' portal.log
            ${portalApp}/bin/clash-verge portal-file
            grep -Fx 'FILE file:///run/user/1234/doc/xdg-open-test/received.txt' portal.log
            test "$(cat "$HOME/.sandboxes/telegram-desktop/portal-received")" = 'private app file'
            mkdir -p "$XDG_RUNTIME_DIR/doc/unselected"
            printf '%s\n' 'unselected document' >"$XDG_RUNTIME_DIR/doc/unselected/secret.txt"
            chmod 000 "$XDG_RUNTIME_DIR/doc/unselected"
            if ! ${fileChooserProbe}/bin/clash-verge filechooser >filechooser.log 2>&1; then
              cat filechooser.log
              cat portal.log.filechooser || true
              cat "$HOME/.local/state/managed-apps/clash-verge/app.log" || true
              cat "$HOME/.sandboxes/clash-verge/filechooser-terminal-invocations" || true
              cat "$terminal_report" || true
              exit 1
            fi
            grep -Fx 'Selected portal document: private app file' filechooser.log
            if ! ${fileChooserNamespaceProbe}/bin/peazip filechooser-namespace-contract >filechooser-namespace.log 2>&1; then
              cat filechooser-namespace.log
              cat portal.log.filechooser || true
              cat "$HOME/.local/state/managed-apps/peazip/app.log" || true
              exit 1
            fi
            grep -Fx 'Managed FileChooser returned usable caller namespace paths' filechooser-namespace.log
            grep -F '/bin/app-launcher-scope' ${fileChooserProbe}/bin/clash-verge
            if grep -F '/bin/app-launcher-scope' ${portalApp}/bin/clash-verge; then exit 1; fi
            test "$(cat "$HOME/Chooser target/saved.txt")" = 'saved through HOME target grant'
            grep -F ' /run/app-bin/yazi ' "$HOME/.sandboxes/clash-verge/filechooser-mountinfo"
            grep -Fx 'tools=1 config=1' "$HOME/.sandboxes/clash-verge/filechooser-runtime-report"
            grep -F ' /run/app-bin/managed-filechooser-launcher ' "$HOME/.sandboxes/clash-verge/filechooser-mountinfo"
            grep -F ' /run/app-bin/terminal ' "$HOME/.sandboxes/clash-verge/filechooser-mountinfo"
            grep -F 'terminal app-id=termfilechooser title=termfilechooser config=1' "$terminal_report"
            grep -F ' /run/app-filechooser ' "$HOME/.sandboxes/clash-verge/filechooser-mountinfo"
            ${pkgs.python3}/bin/python3 - "$HOME/.sandboxes/clash-verge/filechooser-app-namespaces" \
              "$HOME/.sandboxes/clash-verge/filechooser-rio-namespaces" \
              "$HOME/.sandboxes/clash-verge/filechooser-yazi-namespaces" portal.log.filechooser <<'PY'
    import re
    import sys
    from pathlib import Path

    app_namespaces = Path(sys.argv[1]).read_text(encoding="utf-8").strip()
    yazi_namespaces = Path(sys.argv[3]).read_text(encoding="utf-8").splitlines()
    rio_namespaces = Path(sys.argv[2]).read_text(encoding="utf-8").splitlines()
    assert yazi_namespaces and all(line == app_namespaces for line in yazi_namespaces), (
        "Yazi and the requesting app used different namespaces"
    )
    assert rio_namespaces and all(line == app_namespaces for line in rio_namespaces), (
        "Rio and the requesting app used different namespaces"
    )
    assert len(rio_namespaces) == len(yazi_namespaces), "each Rio chooser must launch one Yazi process"
    expected = {
        "OpenFile single": 0,
        "OpenFile multiple": 0,
        "OpenFile directory": 0,
        "SaveFile save": 0,
        "OpenFile outside": 2,
        "SaveFile readonly-save": 2,
        "OpenFile symlink": 2,
        "OpenFile replace-result": 2,
        "OpenFile oversize-result": 2,
        "OpenFile unsafe-result-mode": 2,
        "OpenFile cancel": 1,
        "OpenFile keys": 0,
        "OpenFile mouse": 0,
        "OpenFile resize": 0,
        "OpenFile interrupt": 2,
        "OpenFile yazi-cancel": 2,
    }
    sessions = set()
    lines = Path(sys.argv[4]).read_text(encoding="utf-8").splitlines()
    for prefix, status in expected.items():
        pattern = re.compile(
            rf"^{re.escape(prefix)} status={status} "
            r"app=managed-app-filechooser-clash-verge-app-([0-9a-f]{32})$"
        )
        matches = [pattern.fullmatch(line) for line in lines]
        if not any(matches):
            raise AssertionError(f"missing session-bound chooser log: {prefix} status={status}")
        sessions.update(match.group(1) for match in matches if match)
    assert len(sessions) == 1, f"one sandbox run used multiple session IDs: {sessions}"
    Path(sys.argv[1]).parent.joinpath("filechooser-primary-session").write_text(
        next(iter(sessions)), encoding="utf-8"
    )
    PY
            ${pkgs.python3}/bin/python3 - portal.log.filechooser <<'PY'
    import re
    import sys
    from pathlib import Path

    lines = Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()
    callers = [line for line in lines if line.startswith("CALLER ")]
    assert callers, "FileChooser Portal mock did not inspect any caller unit"
    for line in callers:
        match = re.fullmatch(
            r"CALLER pid=\d+ session_present=True "
            r"unit=app-dotbase-(managed-app-filechooser-[A-Za-z0-9._-]+-[0-9a-f]{32})"
            r"-u[0-9a-f]{16}\.scope desktop=(.+)",
            line,
        )
        assert match, line
        app_id, desktop_path = match.groups()
        assert Path(desktop_path).name == f"{app_id}.desktop", line
        assert "/applications/" in desktop_path, line
    PY
            ${pkgs.python3}/bin/python3 - portal.log.filechooser <<'PY'
    import re
    import sys
    from pathlib import Path

    expected = {
        "OpenFile coding-grant": 0,
        "OpenFile coding-directory": 0,
        "OpenFile home-target": 0,
        "OpenFile coding-multiple": 0,
        "SaveFile home-target-save": 0,
    }
    lines = Path(sys.argv[1]).read_text(encoding="utf-8").splitlines()
    sessions = set()
    for prefix, status in expected.items():
        pattern = re.compile(
            rf"^{re.escape(prefix)} status={status} "
            r"app=managed-app-filechooser-peazip-app-([0-9a-f]{32})$"
        )
        matches = [pattern.fullmatch(line) for line in lines]
        if not any(matches):
            raise AssertionError(f"missing caller namespace chooser log: {prefix}")
        sessions.update(match.group(1) for match in matches if match)
    assert len(sessions) == 1, f"one PeaZip sandbox run used multiple session IDs: {sessions}"
    PY
            grep -F 'ctty=ok session=' "$HOME/.sandboxes/clash-verge/filechooser-tty-report"
            if grep -aF 'managed chooser tty-probe' "$HOME/.local/state/managed-apps/clash-verge/app.log"; then exit 1; fi
            grep -aF '"component":"launcher"' "$HOME/.local/state/managed-apps/clash-verge/app.log"
            grep -F 'path=/home/app/filechooser-resize raw=1 restored=1 resized=1 interrupted=0' "$terminal_report" || {
              cat "$terminal_report"
              exit 1
            }
            grep -F 'path=/home/app/filechooser-interrupt raw=1 restored=1 resized=0 interrupted=1' "$terminal_report" || {
              cat "$terminal_report"
              exit 1
            }
            ${fileChooserProbe}/bin/clash-verge filechooser-concurrent
            ${pkgs.python3}/bin/python3 - "$HOME/.sandboxes/clash-verge/filechooser-primary-session" portal.log.filechooser <<'PY'
    import re
    import sys
    from pathlib import Path

    primary_session = Path(sys.argv[1]).read_text(encoding="utf-8")
    lines = Path(sys.argv[2]).read_text(encoding="utf-8").splitlines()
    pattern = re.compile(
        r"^OpenFile concurrent-(?:one|two) status=0 "
        r"app=managed-app-filechooser-clash-verge-app-([0-9a-f]{32})$"
    )
    sessions = [match.group(1) for line in lines if (match := pattern.fullmatch(line))]
    assert len(sessions) == 2 and len(set(sessions)) == 1, sessions
    assert sessions[0] != primary_session, "independent app launches reused a chooser session"
    PY
            log_bytes_before="$(stat -c '%s' "$HOME/.local/state/managed-apps/clash-verge/app.log")"
            ${fileChooserNoLogProbe}/bin/clash-verge filechooser-no-log
            test "$(stat -c '%s' "$HOME/.local/state/managed-apps/clash-verge/app.log")" = "$log_bytes_before"
            grep -F 'path=/home/app/yazi-keys raw=1 restored=1 resized=0 interrupted=0' "$terminal_report"
            if ! ${fileChooserProbe}/bin/clash-verge filechooser-latency-under-cap; then
              cat "$terminal_report"
              exit 1
            fi
            grep -F 'latency=under-cap' "$terminal_report"
            if grep -aF 'PTY_LATENCY_FLOOD' "$HOME/.local/state/managed-apps/clash-verge/app.log"; then exit 1; fi
            chmod 700 "$XDG_RUNTIME_DIR/doc/unselected"
            ${portalApp}/bin/clash-verge portal-localhost
            ${portalApp}/bin/clash-verge portal-directory
            grep -Fx 'DIRECTORY' portal.log
            if ${portalApp}/bin/clash-verge portal-stop >portal-stop.log 2>&1; then exit 1; fi
            grep -Fx 'URI mailto:first-error-probe@example.invalid' portal.log
            if grep -F 'URI mailto:should-not-open@example.invalid' portal.log; then exit 1; fi
            ${trayProbePython}/bin/python3 \
              ${./status-notifier-watcher.py} >watcher.log 2>&1 &
            watcher_pid=$!
            trap 'kill "$watcher_pid" 2>/dev/null || true; wait "$watcher_pid" 2>/dev/null || true' EXIT
            for i in {1..100}; do
              if test -e watcher.ready; then break; fi
              sleep .1
            done
            test -e watcher.ready || { cat watcher.log; exit 1; }
            systemctl --user import-environment DISPLAY WAYLAND_DISPLAY XAUTHORITY DBUS_SESSION_BUS_ADDRESS
            systemctl --user start wine-sni-bridge.service
            systemctl --user is-active wine-sni-bridge.service
            for i in {1..50}; do
              if journalctl --user -u wine-sni-bridge.service --no-pager | grep -q 'watcher_ready'; then break; fi
              sleep .1
            done
            journalctl --user -u wine-sni-bridge.service --no-pager | grep 'watcher_ready'
            ${wineTrayProbePython}/bin/python3 ${./status-notifier-xembed-probe.py}
            for i in {1..50}; do
              if test -f watcher.registered && grep -Eq '^org\.kde\.StatusNotifierItem-[0-9]+-[0-9]+$' watcher.registered; then break; fi
              sleep .1
            done
            grep -E '^org\.kde\.StatusNotifierItem-[0-9]+-[0-9]+$' watcher.registered
            systemctl --user stop wine-sni-bridge.service
            ${pkgs.bash}/bin/bash -x ${vTray}/bin/v2rayn tray
            for i in {1..50}; do
              if test -e watcher.registered; then break; fi
              sleep .1
            done
            grep -E '^org\.kde\.StatusNotifierItem-[0-9]+-[0-9]+$' watcher.registered
            for tray_identity in unique pid-id; do
              for tray_member in Event EventGroup; do
                tray_test="$tray_identity-$tray_member"
                rm -f watcher.registered "$HOME/.sandboxes/v2rayn/status-notifier-menu-event"
                ${vTray}/bin/v2rayn tray-event "$tray_identity" "$tray_member" >"tray-event-$tray_test.log" 2>&1 &
                tray_app_pid=$!
                for i in {1..100}; do
                  if test -s watcher.registered; then break; fi
                  sleep .1
                done
                test -s watcher.registered || { cat "tray-event-$tray_test.log"; exit 1; }
                tray_item_name="$(tail -n1 watcher.registered)"
                if ! ${trayProbePython}/bin/python3 ${./status-notifier-event-probe.py} "$tray_item_name" "$tray_member" >"tray-event-request-$tray_test.log" 2>&1; then
                  cat "tray-event-request-$tray_test.log" "tray-event-$tray_test.log"
                  kill "$tray_app_pid" 2>/dev/null || true
                  wait "$tray_app_pid" 2>/dev/null || true
                  exit 1
                fi
                wait "$tray_app_pid" || { cat "tray-event-$tray_test.log"; exit 1; }
                grep -F '1 clicked quit 0' "$HOME/.sandboxes/v2rayn/status-notifier-menu-event"
              done
            done
            for tray_identity in unique pid-id; do
              tray_test="signal-$tray_identity"
              rm -f watcher.registered watcher.layout-updated
              ${vTray}/bin/v2rayn tray-signal "$tray_identity" >"tray-$tray_test.log" 2>&1 &
              tray_app_pid=$!
              for i in {1..100}; do
                if test -s watcher.registered && test -s watcher.layout-updated; then break; fi
                sleep .1
              done
              if ! test -s watcher.layout-updated; then
                cat "tray-$tray_test.log" watcher.log
                kill "$tray_app_pid" 2>/dev/null || true
                wait "$tray_app_pid" 2>/dev/null || true
                exit 1
              fi
              grep -F '/com/canonical/dbusmenu com.canonical.dbusmenu LayoutUpdated' watcher.layout-updated
              wait "$tray_app_pid" || { cat "tray-$tray_test.log"; exit 1; }
            done
            kill "$watcher_pid"
            wait "$watcher_pid" || true
            trap - EXIT
            ${archive}/bin/peazip archive
            grep compressed Output/sample
            ${onlyofficeFcitx}/bin/onlyoffice fcitx-runtime
            ${peazipFcitx}/bin/peazip fcitx-runtime
            ${vscodeFcitx}/bin/vscode fcitx-runtime
            ${office}/bin/onlyoffice office
            grep saved Work/document
            for ns in user mnt pid ipc uts net; do readlink /proc/self/ns/$ns; done > host-ns
            printf '%s\n' '[{"id":7,"app_id":"clash-verge","is_focused":false,"focus_timestamp":{"secs":2,"nanos":3}},{"id":8,"app_id":"clash-verge-rev","is_focused":false,"focus_timestamp":{"secs":4,"nanos":1}}]' >/tmp/niri-windows.json
            : >/tmp/niri-focus.log
            ${activation}/bin/clash-verge
            test "$(cat /tmp/niri-focus.log)" = 8
            ${activation}/bin/clash-verge repeat-open-argument preserved
            test "$(cat /tmp/niri-focus.log)" = 8
            test "$(cat .sandboxes/clash-verge/repeat-open-argument)" = preserved
            echo fixture >Downloads/marker
            touch 下载/marker
            exec 9<Downloads/marker
            for bin in ${v}/bin/v2rayn ${c}/bin/clash-verge; do
              "$bin" first $(sed 's/:/%3A/g' host-ns)
              "$bin" again
              "$bin" forward >core.log 2>&1 &
              pid=$!
              ${pkgs.python3}/bin/python3 -c '
        import socket, time
        for _ in range(100):
            try:
                with socket.create_connection(("127.0.0.1", 18080), 0.1):
                    break
            except OSError:
                time.sleep(0.1)
        else:
            raise SystemExit("local proxy did not listen")
        '
              for attempt in {1..30}; do
                if curl --silent --show-error --noproxy "" -x http://127.0.0.1:18080 --max-time 2 http://192.0.2.44:18081/subscription | grep -q fixture; then
                  break
                fi
                if [ "$attempt" = 30 ]; then cat core.log; exit 1; fi
                sleep .2
              done
              if [ "$bin" = "${c}/bin/clash-verge" ]; then
                echo 'forwarded import' >instance-import-source
                rm -f .sandboxes/clash-verge/portal-received
                "$bin" "$PWD/instance-import-source"
                for i in {1..50}; do
                  if test "$(cat .sandboxes/clash-verge/portal-received 2>/dev/null || true)" = 'forwarded import'; then break; fi
                  sleep .1
                done
                test "$(cat .sandboxes/clash-verge/portal-received)" = 'forwarded import'
              fi
              kill "$pid"
              wait "$pid" || true
            done
            reject() { if "$@"; then exit 1; fi; }
            reject ${disk}/bin/vscode write
            test ! -e /mnt/disk/dev/written
            reject ${file}/bin/clash-verge read
            test ! -e "单个 文件"
            ln -s Downloads/marker "单个 文件"
            reject ${file}/bin/clash-verge read
            rm "单个 文件"
            mkdir "单个 文件"
            reject ${file}/bin/clash-verge read
            rmdir "单个 文件"
            echo fixture >"单个 文件"
            WAYLAND_DISPLAY="$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ${file}/bin/clash-verge read "file://$HOME/单个%20文件"
            reject ${file}/bin/clash-verge read "file://remote$HOME/单个%20文件"
            ${file}/bin/clash-verge import "$HOME/Downloads/marker"
            ${file}/bin/clash-verge --app-import
            test "$(cat .sandboxes/clash-verge/portal-received)" = fixture
            printf '%s\n' "$HOME/.sandboxes/telegram-desktop/Export source/Quarterly report.pdf" \
              >"$XDG_RUNTIME_DIR/app-host-chooser/file"
            ${downloads}/bin/telegram-desktop --app-export
            test "$(cat "$HOME/Exports/Quarterly report.pdf")" = 'export fixture'
            test "$(<"$XDG_RUNTIME_DIR/app-host-chooser/confirmed-destination")" = \
              "$HOME/Exports/Quarterly report.pdf"
            echo fixture >Overlap/first
            ln Overlap/first Overlap/second
            reject ${overlapping}/bin/clash-verge read 2>overlap.log
            grep 'overlapping grants after resolution' overlap.log
            mkdir "开发 工作"
            ln -s "开发 工作" "开发 链接"
            mkfifo "开发 工作/fifo"
            reject ${editor}/bin/vscode write
            rm "开发 工作/fifo"
            ${editor}/bin/vscode write "$HOME/开发 工作"
            test -f "开发 工作/written"
            ${downloads}/bin/telegram-desktop downloads
            test "$(cat /data/downloads/telegram-desktop/created-by-app)" = saved
            mkdir -p "$XDG_RUNTIME_DIR/pulse"
            socat UNIX-LISTEN:"$XDG_RUNTIME_DIR/pulse/native",fork /dev/null >/dev/null 2>&1 &
            pulse_pid=$!
            for i in {1..100}; do
              if test -S "$XDG_RUNTIME_DIR/pulse/native"; then break; fi
              sleep .1
            done
            test -S "$XDG_RUNTIME_DIR/pulse/native"
            test ! -e .sandboxes/steam-run/.steam
            steam-shell -ec '
              test "$GBM_BACKENDS_PATH" = /usr/lib64/gbm:/usr/lib32/gbm
              for bits in 64 32; do
                file -Lb "/usr/lib$bits/gbm/dri_gbm.so" | grep -F "ELF $bits-bit"
              done
            '
            steam-shell -c 'test -s /usr/lib32/libc.so.6 && test -s /usr/lib64/libc.so.6 && test -x "$(command -v steam)" && test ! -d /grants && test -c /dev/dri/renderD128 && test "$1" = first && test "$2" = "second word"' steam-shell-probe first 'second word'
            printf '%s\n' 'command -v steam >/dev/null && echo STEAM_SHELL_INTERACTIVE_OK' 'exit' \
              | script -q -e -c steam-shell /dev/null >steam-shell-tty.log 2>&1
            grep -F STEAM_SHELL_INTERACTIVE_OK steam-shell-tty.log
            wine-shell -ec 'test "$WINEPREFIX" = "$HOME/wineprefix"; test -S "''${PULSE_SERVER#unix:}"; test "$2" = "second word"; wine --version' wine-shell-probe first 'second word'
            printf '%s\n' '[[ $- == *i* ]] && echo WINE_SHELL_INTERACTIVE_OK' 'exit' \
              | script -q -e -c wine-shell /dev/null >wine-shell-tty.log 2>&1
            grep -Fx $'WINE_SHELL_INTERACTIVE_OK\r' wine-shell-tty.log
            wine --version >wine.log 2>&1 || { cat wine.log; exit 1; }
            test "$(readlink .sandboxes/wine/wineprefix/dosdevices/d:)" = /home/app/Downloads
            test "$(readlink .sandboxes/wine/wineprefix/dosdevices/e:)" = /home/app/Games
            test "$(readlink .sandboxes/wine/wineprefix/dosdevices/f:)" = /home/app/Wines
            test "$(readlink .sandboxes/wine/wineprefix/dosdevices/z:)" = /
            test ! -e .sandboxes/wine/.sandboxes
            for i in 1 2; do
              v2rayn >v.log 2>&1 &
              vp=$!
              clash-verge >c.log 2>&1 &
              cp=$!
              for j in {1..90}; do
                if xwininfo -root -tree | grep -q v2rayN && grep -q '新窗口创建成功' c.log; then break; fi
                sleep 1
              done
              xwininfo -root -tree | grep v2rayN || { cat v.log; exit 1; }
              grep '新窗口创建成功' c.log || { cat c.log; exit 1; }
              test -s .sandboxes/v2rayn/.local/share/v2rayN/guiConfigs/guiNDB.db
              test -s .sandboxes/clash-verge/.local/share/io.github.*/verge.yaml
              kill "$vp" "$cp"
              wait "$vp" "$cp" || true
              sleep 2
            done
          firefox_log="$HOME/.local/state/managed-apps/firefox/app.log"
          ${firefoxLogProbe}/bin/firefox hold >firefox-primary.stdout 2>firefox-primary.stderr &
          firefox_primary_pid=$!
          for i in {1..100}; do
            if test -e "$HOME/.sandboxes/firefox/log-probe-ready"; then break; fi
            sleep .1
          done
          test -e "$HOME/.sandboxes/firefox/log-probe-ready" || {
            cat firefox-primary.stdout firefox-primary.stderr
            exit 1
          }
          ${firefoxLogProbe}/bin/firefox log-probe >firefox-forward.stdout 2>firefox-forward.stderr
          grep -Fx 'managed-app stdout probe' firefox-forward.stdout
          grep -Fx 'managed-app stderr probe' firefox-forward.stderr
          for i in {1..100}; do
            if grep -Fq 'managed-app stderr probe' "$firefox_log"; then break; fi
            sleep .1
          done
          grep -F 'managed-app stdout probe' "$firefox_log"
          grep -F 'managed-app stderr probe' "$firefox_log"
          touch "$HOME/.sandboxes/firefox/log-probe-release"
          wait "$firefox_primary_pid"
          grep -F 'managed-app primary hold probe' "$firefox_log"
          test_real_firefox_open() {
            app_id="$1"
            label="$2"
            instance_key="$(cat "/run/current-system/sw/share/managed-apps/$app_id/app.key")"
            test "''${#instance_key}" -eq 24
            firefox_lock="$XDG_RUNTIME_DIR/managed-apps/$instance_key/lock"
            ${pkgs.xdg-utils}/bin/xdg-mime default "$app_id.desktop" x-scheme-handler/http
            ${pkgs.xdg-utils}/bin/xdg-mime default "$app_id.desktop" x-scheme-handler/https
            ${pkgs.xdg-utils}/bin/xdg-mime query default x-scheme-handler/https | grep -Fx "$app_id.desktop"
            ${pkgs.xdg-utils}/bin/xdg-open \
              "http://192.0.2.44:18081/$label-first" >"$label-first-open.log" 2>&1 &
            first_open_pid=$!
            for i in {1..100}; do
              if test -f "$firefox_lock" && ! ${pkgs.util-linux}/bin/flock -n "$firefox_lock" -c true; then break; fi
              sleep .1
            done
            test -f "$firefox_lock"
            gc_root_dir="$XDG_RUNTIME_DIR/managed-apps/$instance_key/gc-roots"
            for i in {1..50}; do
              if test -L "$gc_root_dir/root-0000"; then break; fi
              sleep .1
            done
            test -L "$gc_root_dir/root-0000"
            for i in {1..600}; do
              if grep -Fxq "/$label-first" /tmp/apps-vm-http-requests; then break; fi
              sleep .1
            done
            grep -Fxq "/$label-first" /tmp/apps-vm-http-requests || {
              cat "$label-first-open.log" sway.log "$firefox_log"
              ${pkgs.procps}/bin/pgrep -a firefox || true
              ${pkgs.iproute2}/bin/ip route get 192.0.2.44 || true
              cat /tmp/apps-vm-http-requests
              exit 1
            }
            if ${pkgs.util-linux}/bin/flock -n "$firefox_lock" -c true; then
              cat "$label-first-open.log"
              exit 1
            fi
            ${pkgs.xdg-utils}/bin/xdg-open \
              "http://192.0.2.44:18081/$label-second" >"$label-second-open.log" 2>&1 &
            for i in {1..600}; do
              if grep -Fxq "/$label-second" /tmp/apps-vm-http-requests; then break; fi
              sleep .1
            done
            grep -Fxq "/$label-second" /tmp/apps-vm-http-requests || {
              cat "$label-second-open.log" sway.log "$firefox_log"
              ${pkgs.procps}/bin/pgrep -a firefox || true
              ${pkgs.util-linux}/bin/flock -n "$firefox_lock" -c true && echo "Firefox instance lock was released unexpectedly"
              cat /tmp/apps-vm-http-requests
              exit 1
            }
            if ${pkgs.util-linux}/bin/flock -n "$firefox_lock" -c true; then
              cat "$label-second-open.log"
              echo "Firefox instance lock was released after the second URL"
              exit 1
            fi
          }
          test_reused_sandbox_forwarding() {
            app_id="$1"
            label="$2"
            probe="$3"
            instance_key="$(cat "$probe/share/managed-apps/$app_id/app.key")"
            test "''${#instance_key}" -eq 24
            firefox_lock="$XDG_RUNTIME_DIR/managed-apps/$instance_key/lock"
            probe_home="$HOME/.sandboxes/$app_id"
            rm -f "$probe_home/log-probe-ready" "$probe_home/log-probe-release"
            "$probe/bin/$app_id" hold >"$label-primary.log" 2>&1 &
            primary_pid=$!
            for i in {1..100}; do
              if test -e "$probe_home/log-probe-ready"; then break; fi
              sleep .1
            done
            test -e "$probe_home/log-probe-ready"
            test -f "$firefox_lock"
            if ${pkgs.util-linux}/bin/flock -n "$firefox_lock" -c true; then
              cat "$label-primary.log"
              exit 1
            fi
            gc_root_dir="$XDG_RUNTIME_DIR/managed-apps/$instance_key/gc-roots"
            for i in {1..50}; do
              if test -L "$gc_root_dir/root-0000"; then break; fi
              sleep .1
            done
            test -L "$gc_root_dir/root-0000"
            rm -f "$probe_home/forwarded-$label-first" "$probe_home/forwarded-$label-second"
            APP_LAUNCHER_TIMING=1 "$probe/bin/$app_id" forward-probe \
              "$label-first" >"$label-first-open.log" 2>&1
            grep -F '"outcome":"forwarded"' "$label-first-open.log" >/dev/null
            grep -F '"tree_scans":0' "$label-first-open.log" >/dev/null
            for i in {1..50}; do
              if test -f "$probe_home/forwarded-$label-first"; then break; fi
              sleep .1
            done
            test "$(cat "$probe_home/forwarded-$label-first")" = accepted
            APP_LAUNCHER_TIMING=1 "$probe/bin/$app_id" forward-probe \
              "$label-second" >"$label-second-open.log" 2>&1
            grep -F '"outcome":"forwarded"' "$label-second-open.log" >/dev/null
            grep -F '"tree_scans":0' "$label-second-open.log" >/dev/null
            for i in {1..50}; do
              if test -f "$probe_home/forwarded-$label-second"; then break; fi
              sleep .1
            done
            test "$(cat "$probe_home/forwarded-$label-second")" = accepted
            if ${pkgs.util-linux}/bin/flock -n "$firefox_lock" -c true; then
              cat "$label-second-open.log"
              exit 1
            fi
            touch "$probe_home/log-probe-release"
            wait "$primary_pid"
          }
          test_real_firefox_open firefox firefox
          test_reused_sandbox_forwarding firefox firefox ${firefoxLogProbe}
          test_reused_sandbox_forwarding firefox-developer-edition firefox-developer-edition ${firefoxDeveloperLogProbe}
          kill "$pulse_pid"
          wait "$pulse_pid" || true
  '';
in
pkgs.testers.nixosTest {
  name = "managed-apps";
  nodes.machine = {
    imports = [
      ../modules/apps
      ../modules/services/socks-tun.nix
    ];
    virtualisation.memorySize = 4096;
    virtualisation.diskSize = 8192;
    virtualisation.cores = 4;
    boot.kernelModules = [ "vgem" ];
    users.users.alice = {
      isNormalUser = true;
      uid = 1234;
    };
    users.users.bob.isNormalUser = true;
    services.socks-tun = {
      enable = true;
      bypassUsers = [ "alice" ];
    };
    desktop.apps =
      lib.genAttrs [ "v2rayn" "clash-verge" ] (_: {
        enable = true;
        entries.app.route = "bypass";
      })
      // {
        wine.enable = true;
        "steam-shell".enable = true;
        firefox = {
          enable = true;
          entries.app.xdgOpen = "host";
        };
        firefox-developer-edition = {
          enable = true;
          entries.app.xdgOpen = "host";
        };
      };
    environment.systemPackages = with pkgs; [
      sway
      xorg-server
      xauth
      xwininfo
      python3
      curl
      xdg-utils
      socat
      util-linux
    ];
    system.extraDependencies = [
      v
      vTray
      c
      activation
      editor
      portalApp
      portalSettingsProbe
      fileChooserProbe
      fileChooserNoLogProbe
      fileChooserNamespaceProbe
      managedChooserCli
      fileChooserDispatcherConfig
      fileChooserCapabilityConfig
      chooserDaemon
      file
      disk
      archive
      office
      onlyofficeFcitx
      peazipFcitx
      vscodeFcitx
      downloads
      wechatWayland
      qqWaylandX11
      overlapping
      fileManagerProbe
      portalFileManagerProbe
      firefoxLogProbe
      firefoxDeveloperLogProbe
    ];
    xdg.mime.defaultApplications = {
      "x-scheme-handler/http" = [ "firefox.desktop" ];
      "x-scheme-handler/https" = [ "firefox.desktop" ];
    };
  };
  testScript = ''
    machine.wait_for_unit("multi-user.target")
    machine.succeed("mkdir -p /tmp/.X11-unix /srv/fixture; chmod 1777 /tmp/.X11-unix; echo fixture >/srv/fixture/subscription")
    machine.succeed("ip address add 192.0.2.44/32 dev lo; mkdir -p /mnt/disk/dev; chmod 777 /mnt/disk/dev")
    machine.succeed("touch /tmp/apps-vm-http-requests; chmod 666 /tmp/apps-vm-http-requests")
    machine.succeed("systemd-run --unit=apps-vm-http python3 ${./apps-vm-http-server.py} /srv/fixture /tmp/apps-vm-http-requests")
    machine.succeed("for i in {1..50}; do if curl --noproxy '*' --fail --silent --connect-timeout 1 http://192.0.2.44:18081/subscription >/dev/null; then break; fi; sleep .1; done; grep -Fx '/subscription' /tmp/apps-vm-http-requests")
    machine.succeed("systemctl start socks-tun; ip rule | grep 0x55")
    machine.succeed("nft 'add chain inet socks_tun_bypass verify { type filter hook output priority -149; }'")
    machine.succeed("nft add rule inet socks_tun_bypass verify ip daddr 192.0.2.44 tcp dport 18081 meta mark 0x55 counter")
    machine.succeed("for d in /mnt /media /data /run/media /dev/shm; do mkdir -p $d; touch $d/marker; chmod 666 $d/marker; done")
    machine.succeed("mkdir -p /data/downloads/telegram-desktop /data/files /data/coding '/home/alice/Chooser target'; echo 'download fixture' >/data/downloads/telegram-desktop/marker; echo 'shared fixture' >/data/files/outgoing; echo 'coding fixture' >/data/coding/a; echo 'home target fixture' >'/home/alice/Chooser target/readme.txt'; chown -R alice:users /data '/home/alice/Chooser target'")
    machine.succeed("install -d -o alice -g users /home/alice/.local /home/alice/.local/share /home/alice/.local/share/dbus-1 /home/alice/.local/share/dbus-1/services; cat >/home/alice/.local/share/dbus-1/services/org.freedesktop.portal.Desktop.service <<'EOF'\n[D-BUS Service]\nName=org.freedesktop.portal.Desktop\nExec=${trayProbePython}/bin/python3 ${./xdg-portal-mock.py} ${downloads}/bin/telegram-desktop /home/alice/portal.log ${pkgs.glib.out}/lib/libgio-2.0.so.0 ${pkgs.glib.out}/lib/libgobject-2.0.so.0 ${pkgs.systemd}/lib/libsystemd.so.0\nEOF\nchown alice:users /home/alice/.local/share/dbus-1/services/org.freedesktop.portal.Desktop.service")
    machine.succeed("cat >/home/alice/.local/share/dbus-1/services/org.freedesktop.impl.portal.desktop.termfilechooser_rs.service <<'EOF'\n[D-BUS Service]\nName=org.freedesktop.impl.portal.desktop.termfilechooser_rs\nExec=${chooserDaemon}\nEOF")
    machine.succeed("loginctl enable-linger alice; systemctl start user@1234.service")
    machine.fail("su - bob -c '${v}/bin/v2rayn first'")
    machine.succeed("su - alice -c 'XDG_RUNTIME_DIR=/run/user/1234 ${check}'", timeout=360)
    machine.wait_until_succeeds("grep -Fx '/firefox-first' /tmp/apps-vm-http-requests", timeout=30)
    machine.succeed("nft list chain inet socks_tun_bypass verify | grep -E 'counter packets [1-9]'")
    machine.succeed("test -z \"$(find /home/alice/.local/share/applications -maxdepth 1 -type f -name 'managed-app-filechooser-*.desktop' -print -quit)\"")
    machine.succeed("mkdir -p '/home/alice/开发 工作/nested'; mount -t tmpfs tmpfs '/home/alice/开发 工作/nested'")
    result = machine.succeed("su - alice -c '${editor}/bin/vscode write' 2>&1 || true")
    assert '"reason":"mount boundary"' in result
  '';
}
