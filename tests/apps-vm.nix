{
  pkgs ? import <nixpkgs> { config.allowUnfree = true; },
}:
let
  inherit (pkgs) lib;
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
            ${if id == "onlyoffice" then ''
              test "$QT_PLUGIN_PATH" = "/usr/${pkgs.qt5.qtbase.qtPluginPrefix}"
              test -f "$QT_PLUGIN_PATH/platforminputcontexts/libfcitx5platforminputcontextplugin.so"
            '' else if id == "peazip" then ''
              test "$QT_PLUGIN_PATH" = "/usr/${pkgs.qt6.qtbase.qtPluginPrefix}"
              test -f "$QT_PLUGIN_PATH/platforminputcontexts/libfcitx5platforminputcontextplugin.so"
            '' else ''
              test -z "''${QT_PLUGIN_PATH-}"
            ''}
            printf '%s\n' '${id}: fcitx runtime paths are correct'
            exit 0
          fi
        ''}
        ${lib.optionalString (id == "v2rayn") ''
          if [ "''${1-}" = tray ]; then
            ${trayProbePython}/bin/python3 ${./status-notifier-app-probe.py}
            exit 0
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
  fileChooserEntryProbe = pkgs.writeShellScriptBin "managed-filechooser" ''
    [ "$#" = 1 ] || exit 2
    case "$1" in --managed-filechooser-request=*) ;; *) exit 2 ;; esac
    exec ${pkgs.python3}/bin/python3 - "''${1#*=}" <<'PY'
    import base64
    import fcntl
    import json
    import os
    import signal
    import subprocess
    import struct
    import sys
    import termios
    import time

    token = sys.argv[1]
    token += "=" * ((4 - len(token) % 4) % 4)
    request = json.loads(base64.urlsafe_b64decode(token).decode("utf-8"))
    mode = request["mode"]
    multiple = request["multiple"]
    initial_path = request["path"]
    result_file = request["result"]
    tty_descriptor = os.open("/dev/tty", os.O_RDONLY | os.O_CLOEXEC)
    os.dup2(tty_descriptor, 0)
    if tty_descriptor > 2:
        os.close(tty_descriptor)
    with open(os.path.join(os.environ["HOME"], "filechooser-mountinfo"), "wb") as output:
        output.write(open("/proc/self/mountinfo", "rb").read())
    tty_descriptor = os.open("/dev/tty", os.O_RDONLY | os.O_CLOEXEC)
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
        status = subprocess.run(
            ["/run/filechooser-tools/yazi", f"--chooser-file={result_file}", initial_path],
            check=False,
        ).returncode
        raise SystemExit(status or (0 if os.path.getsize(result_file) else 1))
    if initial_path in (
        "/home/app/filechooser-latency-under-cap",
        "/home/app/filechooser-latency-at-cap",
    ):
        import threading
        import tty

        record_path = os.path.join(os.environ["HOME"], "filechooser-latency-record")
        stop = threading.Event()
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
                        raise SystemExit(0)
                    sequence, _sent = line.split(b" ", 1)
                    output.write(f"{sequence.decode()} {time.monotonic_ns()}\n")
    if initial_path == "/home/app/filechooser-resize":
        resized = [False]

        def receive_resize(_number, _frame):
            resized[0] = True

        signal.signal(signal.SIGWINCH, receive_resize)
        deadline = time.monotonic() + 4
        while not resized[0] and time.monotonic() < deadline:
            time.sleep(0.02)
        if not resized[0]:
            raise SystemExit("chooser did not receive terminal resize")
        selected = [os.path.join(os.environ["HOME"], "portal-source")]
        with open(result_file, "w", encoding="utf-8") as output:
            output.write("".join(path + "\n" for path in selected))
        raise SystemExit(0)
    if initial_path == "/home/app/filechooser-interrupt":
        while True:
            time.sleep(30)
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
    with open(result_file, "w", encoding="utf-8") as output:
        output.write("".join(path + "\n" for path in selected))
    PY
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
          configFor = portalOpen: backendProbeConfig portalOpen;
          configTarget = "/run/probe-config";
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
          configFor = portalOpen: backendProbeConfig portalOpen;
          configTarget = "/run/probe-config";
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
          configFor = portalOpen: backendProbeConfig portalOpen;
          configTarget = "/run/probe-config";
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
    app.fileChooser = "desktop";
    app.grants.input = {
      purpose = "import";
      mode = "ro";
      source.home = "Chooser input.txt";
      reason = "FileChooser VM test";
    };
  };
  fileChooserProbeBackend = {
    fileChooserBackend = "probe";
    fileChooserBackends.probe = {
      command = [ "${fileChooserEntryProbe}/bin/managed-filechooser" ];
      executableName = "managed-filechooser";
      runtimePackages = [ pkgs.coreutils pkgs.yazi ];
      environment.TERM = "xterm-256color";
      capabilities = {
        multiple = true;
        directory = true;
        save = true;
        initialDirectory = true;
      };
    };
  };
  fileChooserProbe = probe "clash-verge" fileChooserProbeSettings fileChooserProbeBackend;
  fileChooserNoLogProbe = probe "clash-verge"
    (lib.recursiveUpdate fileChooserProbeSettings { app.logging.enable = false; })
    fileChooserProbeBackend;
  directChooserTerminal = pkgs.writeShellScriptBin "apps-vm-chooser-terminal" ''
    exec ${pkgs.python3}/bin/python3 ${./apps-vm-chooser-terminal.py} "$@"
  '';
  fallbackChooser = pkgs.writeShellScriptBin "filechooser-fallback-probe" ''
    printf '%s\n' "$@" > "$FILECHOOSER_FALLBACK_LOG"
  '';
  fileChooserDispatcher =
    (import (pkgs.path + "/nixos/lib/eval-config.nix") {
      inherit pkgs;
      modules = [
        ../modules/fileChooser
        {
          desktop.fileChooser = {
            backend = "probe";
            backends.probe = {
              command = [ "${pkgs.hello}/bin/hello" ];
              executableName = "probe-chooser";
              portalChooser = [ "${fallbackChooser}/bin/filechooser-fallback-probe" "--configured-option" "option-value" ];
              capabilities = {
                multiple = true;
                directory = true;
                save = true;
                initialDirectory = true;
              };
            };
            managedEntries."managed-app-filechooser-clash-verge-app" = {
              launcher = "${fileChooserProbe}/bin/clash-verge-file-chooser";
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
          };
        }
      ];
    }).config.desktop.fileChooser.portalWrapper;
  fileChooserCapabilityDispatcher =
    (import (pkgs.path + "/nixos/lib/eval-config.nix") {
      inherit pkgs;
      modules = [
        ../modules/fileChooser
        {
          desktop.fileChooser = {
            backend = "probe";
            backends.probe = {
              command = [ "${pkgs.hello}/bin/hello" ];
              executableName = "probe-chooser";
              capabilities = {
                multiple = false;
                directory = false;
                save = false;
                initialDirectory = false;
              };
            };
          };
        }
      ];
    }).config.desktop.fileChooser.portalWrapper;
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
        : >apps-vm-terminal-report
        ${portalSettingsProbe}/bin/clash-verge portal-settings
        test -e portal.log.ready || { cat portal-mock.log; exit 1; }
        fallback_log="$XDG_RUNTIME_DIR/filechooser-fallback.log"
        FILECHOOSER_FALLBACK_LOG="$fallback_log" env -u TERMCMD \
          ${fileChooserDispatcher}/bin/managed-filechooser \
          1 0 0 /home/app /tmp/unused-output 0 ordinary-probe
        printf '%s\n' \
          '--configured-option' \
          'option-value' \
          '1' '0' '0' '/home/app' '/tmp/unused-output' '0' 'ordinary-probe' \
          >"$XDG_RUNTIME_DIR/filechooser-fallback-expected"
        diff -u "$XDG_RUNTIME_DIR/filechooser-fallback-expected" "$fallback_log"
        if ${fileChooserDispatcher}/bin/managed-filechooser \
          2 0 0 /home/app /tmp/unused-output 0 ordinary-probe; then
          exit 1
        fi
        if ${fileChooserDispatcher}/bin/managed-filechooser \
          1 1 0 /home/app /tmp/unused-output 0 ordinary-probe; then
          exit 1
        fi
        if ${fileChooserCapabilityDispatcher}/bin/managed-filechooser \
          1 0 0 /home/app /tmp/unused-output 0 ordinary-probe; then
          exit 1
        fi
        if ${fileChooserDispatcher}/bin/managed-filechooser \
          0 0 0 /home/app /tmp/unused-output 0 managed-app-filechooser-unregistered; then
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
          cat apps-vm-terminal-report || true
          exit 1
        fi
        grep -Fx 'Selected portal document: private app file' filechooser.log
        grep -F ' /run/app-bin/managed-filechooser ' "$HOME/.sandboxes/clash-verge/filechooser-mountinfo"
        grep -Fx 'OpenFile single status=0 app=managed-app-filechooser-clash-verge-app' portal.log.filechooser
        grep -Fx 'OpenFile multiple status=0 app=managed-app-filechooser-clash-verge-app' portal.log.filechooser
        grep -Fx 'OpenFile directory status=0 app=managed-app-filechooser-clash-verge-app' portal.log.filechooser
        grep -Fx 'SaveFile save status=0 app=managed-app-filechooser-clash-verge-app' portal.log.filechooser
        grep -Fx 'OpenFile outside status=1 app=managed-app-filechooser-clash-verge-app' portal.log.filechooser
        grep -Fx 'SaveFile readonly-save status=1 app=managed-app-filechooser-clash-verge-app' portal.log.filechooser
        grep -Fx 'OpenFile symlink status=1 app=managed-app-filechooser-clash-verge-app' portal.log.filechooser
        grep -Fx 'OpenFile replace-result status=1 app=managed-app-filechooser-clash-verge-app' portal.log.filechooser
        grep -Fx 'OpenFile oversize-result status=1 app=managed-app-filechooser-clash-verge-app' portal.log.filechooser
        grep -Fx 'OpenFile unsafe-result-mode status=1 app=managed-app-filechooser-clash-verge-app' portal.log.filechooser
        grep -Fx 'OpenFile cancel status=1 app=managed-app-filechooser-clash-verge-app' portal.log.filechooser
        grep -Fx 'OpenFile keys status=0 app=managed-app-filechooser-clash-verge-app' portal.log.filechooser
        grep -Fx 'OpenFile mouse status=0 app=managed-app-filechooser-clash-verge-app' portal.log.filechooser
        grep -Fx 'OpenFile resize status=0 app=managed-app-filechooser-clash-verge-app' portal.log.filechooser
        grep -Fx 'OpenFile interrupt status=1 app=managed-app-filechooser-clash-verge-app' portal.log.filechooser
        grep -Fx 'OpenFile yazi-cancel status=1 app=managed-app-filechooser-clash-verge-app' portal.log.filechooser
        grep -F 'ctty=ok session=' "$HOME/.sandboxes/clash-verge/filechooser-tty-report"
        if grep -aF 'managed chooser tty-probe' "$HOME/.local/state/managed-apps/clash-verge/app.log"; then exit 1; fi
        grep -aF '"component":"launcher"' "$HOME/.local/state/managed-apps/clash-verge/app.log"
        grep -F 'path=/home/app/filechooser-resize raw=1 restored=1 resized=1 interrupted=0' apps-vm-terminal-report
        grep -F 'path=/home/app/filechooser-interrupt raw=1 restored=1 resized=0 interrupted=1' apps-vm-terminal-report
        no_log_result="$HOME/.sandboxes/clash-verge/.local/state/managed-app-filechooser/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        mkdir -p "$(dirname "$no_log_result")"
        : >"$no_log_result"
        chmod 600 "$no_log_result"
        no_log_token="$(${pkgs.python3}/bin/python3 -c 'import base64,json; print(base64.urlsafe_b64encode(json.dumps({"mode":"open","multiple":False,"path":"/home/app/yazi-keys","result":"/home/app/.local/state/managed-app-filechooser/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},separators=(",", ":")).encode()).decode().rstrip("="))')"
        log_bytes_before="$(stat -c '%s' "$HOME/.local/state/managed-apps/clash-verge/app.log")"
        ${directChooserTerminal}/bin/apps-vm-chooser-terminal \
          ${fileChooserNoLogProbe}/bin/clash-verge-file-chooser \
          "--managed-filechooser-request=$no_log_token"
        test "$(<"$no_log_result")" = /home/app/yazi-keys/z-keyboard-target.txt
        test "$(stat -c '%s' "$HOME/.local/state/managed-apps/clash-verge/app.log")" = "$log_bytes_before"
        grep -F 'path=/home/app/yazi-keys raw=1 restored=1 resized=0 interrupted=0' apps-vm-terminal-report
        latency_log="$HOME/.local/state/managed-apps/clash-verge/app.log"
        latency_result="$HOME/.sandboxes/clash-verge/.local/state/managed-app-filechooser/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
        mkdir -p "$(dirname "$latency_result")"
        : >"$latency_result"
        chmod 600 "$latency_result"
        latency_under_token="$(${pkgs.python3}/bin/python3 -c 'import base64,json; print(base64.urlsafe_b64encode(json.dumps({"mode":"open","multiple":False,"path":"/home/app/filechooser-latency-under-cap","result":"/home/app/.local/state/managed-app-filechooser/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"},separators=(",", ":")).encode()).decode().rstrip("="))')"
        : >"$latency_log"
        ${directChooserTerminal}/bin/apps-vm-chooser-terminal \
          ${fileChooserProbe}/bin/clash-verge-file-chooser \
          "--managed-filechooser-request=$latency_under_token"
        latency_at_token="$(${pkgs.python3}/bin/python3 -c 'import base64,json; print(base64.urlsafe_b64encode(json.dumps({"mode":"open","multiple":False,"path":"/home/app/filechooser-latency-at-cap","result":"/home/app/.local/state/managed-app-filechooser/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"},separators=(",", ":")).encode()).decode().rstrip("="))')"
        ${pkgs.coreutils}/bin/truncate -s 16777216 "$latency_log"
        ${directChooserTerminal}/bin/apps-vm-chooser-terminal \
          ${fileChooserProbe}/bin/clash-verge-file-chooser \
          "--managed-filechooser-request=$latency_at_token"
        test "$(stat -c '%s' "$latency_log")" -le 16777216
        grep -aF '[managed-app log truncated: older output removed]' "$latency_log"
        if grep -aF 'PTY_LATENCY_FLOOD' "$latency_log"; then exit 1; fi
        ${pkgs.python3}/bin/python3 -c 'import sys; from pathlib import Path; assert b"\x1b" not in Path(sys.argv[1]).read_bytes(), "raw PTY escape bytes reached the app log"' "$latency_log"
        grep -F 'latency=under-cap' apps-vm-terminal-report
        grep -F 'latency=at-cap' apps-vm-terminal-report
        ${pkgs.python3}/bin/python3 -c 'from pathlib import Path; home=Path.home(); under=float((home/"filechooser-latency-under-cap.stats").read_text().splitlines()[0].split("=")[1]); capped=float((home/"filechooser-latency-at-cap.stats").read_text().splitlines()[0].split("=")[1]); difference=abs(under-capped); print(f"FileChooser PTY latency p95: under-cap={under:.3f}ms at-cap={capped:.3f}ms diff={difference:.3f}ms"); assert difference <= 20, f"log-cap latency delta exceeded 20ms p95: {difference:.3f}ms"'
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
        test ! -e .sandboxes/steam-run/.steam
        ${
          (import ../modules/apps/steam/package.nix { inherit pkgs; })
        }/bin/steam-run bash -ec 'test -s /usr/lib32/libc.so.6 && test -s /usr/lib64/libc.so.6 && test ! -d /grants && test ! -c /dev/dri/renderD128'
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
      mkdir -p "$XDG_RUNTIME_DIR/pulse"
      socat UNIX-LISTEN:"$XDG_RUNTIME_DIR/pulse/native",fork /dev/null >/dev/null 2>&1 &
      pulse_pid=$!
      for i in {1..100}; do
        if test -S "$XDG_RUNTIME_DIR/pulse/native"; then break; fi
        sleep .1
      done
      test -S "$XDG_RUNTIME_DIR/pulse/native"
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
      fileChooserDispatcher
      fileChooserCapabilityDispatcher
      directChooserTerminal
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
    machine.succeed("mkdir -p /data/downloads/telegram-desktop /data/files; echo 'download fixture' >/data/downloads/telegram-desktop/marker; echo 'shared fixture' >/data/files/outgoing; chown -R alice:users /data")
    machine.succeed("install -d -o alice -g users /home/alice/.local /home/alice/.local/share /home/alice/.local/share/dbus-1 /home/alice/.local/share/dbus-1/services; cat >/home/alice/.local/share/dbus-1/services/org.freedesktop.portal.Desktop.service <<'EOF'\n[D-BUS Service]\nName=org.freedesktop.portal.Desktop\nExec=${trayProbePython}/bin/python3 ${./xdg-portal-mock.py} ${downloads}/bin/telegram-desktop /home/alice/portal.log ${fileChooserDispatcher}/bin/managed-filechooser ${directChooserTerminal}/bin/apps-vm-chooser-terminal\nEOF\nchown alice:users /home/alice/.local/share/dbus-1/services/org.freedesktop.portal.Desktop.service")
    machine.succeed("loginctl enable-linger alice; systemctl start user@1234.service")
    machine.fail("su - bob -c '${v}/bin/v2rayn first'")
    machine.succeed("su - alice -c 'XDG_RUNTIME_DIR=/run/user/1234 ${check}'", timeout=360)
    machine.wait_until_succeeds("grep -Fx '/firefox-first' /tmp/apps-vm-http-requests", timeout=30)
    machine.succeed("nft list chain inet socks_tun_bypass verify | grep -E 'counter packets [1-9]'")
    machine.succeed("mkdir -p '/home/alice/开发 工作/nested'; mount -t tmpfs tmpfs '/home/alice/开发 工作/nested'")
    result = machine.succeed("su - alice -c '${editor}/bin/vscode write' 2>&1 || true")
    assert '"reason":"mount boundary"' in result
  '';
}
