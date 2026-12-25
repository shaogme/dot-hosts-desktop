{
  config,
  pkgs,
  lib,
  options,
  ...
}:

with lib;

let
  cfg = config.desktop.fileManager.yazi;
  configBuilder = import ./config.nix {
    inherit pkgs lib;
    cfg = config.desktop.fileManager.yazi;
  };
  finalPackage = configBuilder.finalPackage;
  allEtcFiles = configBuilder.etcFiles;
  allHmConfigFiles = configBuilder.hmConfigFiles;
  fileChooserConfig = import ./config.nix {
    inherit pkgs lib;
    cfg = config.desktop.fileManager.yazi;
    portalOpen = false;
    terminalKeybinds = false;
    chooserMode = true;
  };
  fileChooserEntryPkg = pkgs.writeShellScriptBin "managed-filechooser" ''
    [ "$#" = 1 ] || exit 2
    case "$1" in --managed-filechooser-request=*) ;; *) exit 2 ;; esac
    exec ${pkgs.python3}/bin/python3 - "''${1#*=}" <<'PY'
    import base64
    import json
    import os
    import re
    import subprocess
    import sys

    token = sys.argv[1]
    token += "=" * ((4 - len(token) % 4) % 4)
    request = json.loads(base64.urlsafe_b64decode(token).decode("utf-8"))
    tty_descriptor = os.open("/dev/tty", os.O_RDONLY | os.O_CLOEXEC)
    os.dup2(tty_descriptor, 0)
    if tty_descriptor > 2:
        os.close(tty_descriptor)
    mode = request.get("mode")
    multiple = request.get("multiple")
    initial_path = request.get("path")
    result_file = request.get("result")
    if mode not in ("open", "directory", "save") or not isinstance(multiple, bool):
        raise SystemExit(2)
    if (mode == "directory" or mode == "save") and multiple:
        raise SystemExit(2)
    expected_prefix = os.path.join(os.environ["HOME"], ".local/state/managed-app-filechooser/")
    if not isinstance(result_file, str) or not result_file.startswith(expected_prefix):
        raise SystemExit(2)
    if re.fullmatch(r"[a-f0-9]{32}", os.path.basename(result_file)) is None:
        raise SystemExit(2)
    if not isinstance(initial_path, str) or not initial_path.startswith("/"):
        initial_path = os.environ["HOME"]
    if mode == "save" and not os.path.lexists(initial_path):
        descriptor = os.open(
            initial_path,
            os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW,
            0o600,
        )
        os.close(descriptor)
    if mode == "directory":
        cwd_file = result_file + ".cwd"
        command = [
            "${finalPackage}/bin/yazi",
            f"--chooser-file={result_file}",
            f"--cwd-file={cwd_file}",
            initial_path,
        ]
    else:
        cwd_file = None
        command = ["${finalPackage}/bin/yazi", f"--chooser-file={result_file}", initial_path]
    status = subprocess.run(command, check=False).returncode
    if cwd_file is not None:
        if status == 0 and not os.path.getsize(result_file) and os.path.getsize(cwd_file):
            with open(cwd_file, "rb") as source, open(result_file, "wb") as destination:
                destination.write(source.read())
        try:
            os.unlink(cwd_file)
        except FileNotFoundError:
            pass
    if status != 0 or not os.path.getsize(result_file):
        raise SystemExit(status or 1)
    PY
  '';

  chooserRunner = ''
    run_yazi_chooser() {
      terminal_command="$1"
      multiple="$2"
      directory="$3"
      save="$4"
      path="$5"
      out="$6"

      cmd="${finalPackage}/bin/yazi"
      termcmd="''${TERMCMD:-$terminal_command}"
      if [ "$save" = "1" ]; then
        set -- --chooser-file="$out" "$path"
      elif [ "$directory" = "1" ]; then
        set -- --chooser-file="$out" --cwd-file="$out.1" "$path"
      elif [ "$multiple" = "1" ]; then
        set -- --chooser-file="$out" "$path"
      else
        set -- --chooser-file="$out" "$path"
      fi

      command="$termcmd $cmd"
      for arg in "$@"; do
        command="$command $(printf '%q' "$arg")"
      done
      eval "$command"

      if [ "$directory" = "1" ]; then
        if [ ! -s "$out" ] && [ -s "$out.1" ]; then
          ${pkgs.coreutils}/bin/cat "$out.1" > "$out"
        fi
        ${pkgs.coreutils}/bin/rm -f "$out.1"
      fi
    }
  '';

  exportConfirmation = pkgs.writeShellScript "app-host-chooser-confirm-export" ''
    set -eu
    source_path="$1"
    destination_path="$2"
    printf '%s\n' 'Export this file?' "Source: $source_path" "Destination: $destination_path"
    printf '%s' 'Type yes to confirm: '
    IFS= read -r answer
    [ "$answer" = "yes" ]
  '';

  # 生成桌面启动项 (yazi.desktop)，赋予更高优先级以在 buildEnv 合并时优先选用
  yaziDesktopItem = lib.hiPrio (
    pkgs.makeDesktopItem {
      name = "yazi";
      desktopName = "Yazi";
      comment = "极速现代终端文件管理器";
      icon = "system-file-manager";
      exec = "${cfg.terminal} -e yazi %u";
      terminal = false;
      type = "Application";
      categories = [
        "Utility"
        "FileManager"
      ];
      mimeTypes = [ "inode/directory" ];
    }
  );

  # Shell 包装函数脚本 (退出时自动切换当前终端工作路径)
  shellWrapperCode = ''
    function ${cfg.shellIntegration.shellWrapperName}() {
      local tmp="$(mktemp -t "yazi-cwd.XXXXXX")" cwd
      command yazi "$@" --cwd-file="$tmp"
      if cwd="$(command cat -- "$tmp")" && [ -n "$cwd" ] && [ "$cwd" != "$PWD" ]; then
        builtin cd -- "$cwd"
      fi
      rm -f -- "$tmp"
    }
    ${optionalString cfg.shellIntegration.enableAliasYy "alias yy=${cfg.shellIntegration.shellWrapperName}"}
  '';

  # 生成供 termfilechooser 等桌面门户使用的 Yazi 文件选择器包装脚本
  yaziWrapperPkg = pkgs.writeShellScriptBin "yazi-wrapper.sh" ''
    set -e

    # 保证终端模拟器与基础命令行工具在 PATH 中可寻址
    export PATH="/run/wrappers/bin:/run/current-system/sw/bin:/etc/profiles/per-user/''${USER:-$(id -un)}/bin:$HOME/.nix-profile/bin:$PATH"

    multiple="$1"
    directory="$2"
    save="$3"
    path="$4"
    out="$5"
    debug="$6"
    shift 7 # the portal caller id follows the request flags

    if [ "$debug" = "1" ]; then
        set -x
    fi
    ${chooserRunner}
    run_yazi_chooser \
      "${cfg.terminal} --app-id=termfilechooser --title-placeholder=termfilechooser -e" \
      "$multiple" "$directory" "$save" "$path" "$out"
  '';

  hostChooserPkg = pkgs.writeShellScriptBin "app-host-chooser" ''
    set -eu
    ${chooserRunner}
    if [ "''${1-}" = "--confirm-export" ]; then
      [ "$#" = 5 ] && [ "$2" = "--source" ] && [ "$4" = "--destination" ] || exit 2
      case "$3" in /*) ;; *) exit 2 ;; esac
      case "$5" in /*) ;; *) exit 2 ;; esac
      command="${cfg.terminal} --app-id=app-host-chooser --title-placeholder=app-host-chooser -e ${pkgs.bashInteractive}/bin/bash ${exportConfirmation}"
      command="$command $(printf '%q' "$3") $(printf '%q' "$5")"
      exec ${pkgs.bash}/bin/bash -c "$command"
    fi

    mode=""
    initial_path=""
    result_file=""
    while [ "$#" -gt 0 ]; do
      case "$1" in
        --mode) [ "$#" -ge 2 ] || exit 2; mode="$2"; shift 2 ;;
        --initial-path) [ "$#" -ge 2 ] || exit 2; initial_path="$2"; shift 2 ;;
        --result-file) [ "$#" -ge 2 ] || exit 2; result_file="$2"; shift 2 ;;
        *) exit 2 ;;
      esac
    done
    case "$mode" in file|directory) ;; *) exit 2 ;; esac
    case "$initial_path" in /*) ;; *) exit 2 ;; esac
    case "$result_file" in /*) ;; *) exit 2 ;; esac
    directory=0
    [ "$mode" = "directory" ] && directory=1
    run_yazi_chooser \
      "${cfg.terminal} --app-id=app-host-chooser --title-placeholder=app-host-chooser -e" \
      0 "$directory" 0 "$initial_path" "$result_file"
  '';

in
{
  options.desktop.fileManager.yazi = {
    enable = mkOption {
      type = types.bool;
      default = true;
      description = "是否启用 Yazi 现代化极速终端文件管理器。";
    };

    package = mkPackageOption pkgs "yazi" { };

    finalPackage = mkOption {
      type = types.package;
      readOnly = true;
      default = finalPackage;
      description = "经过 extraPackages 依赖扩展包装后的最终 Yazi 软件包。";
    };

    terminal = mkOption {
      type = types.str;
      description = "启动 Yazi 终端文件管理器的终端模拟器命令（必须显式配置，禁止提供默认 fallback）。";
    };

    terminalKeybind = mkOption {
      type =
        types.coercedTo types.str
          (cmd: {
            enable = true;
            command = cmd;
          })
          (
            types.submodule (
              { config, ... }: {
                options = {
                  enable = mkOption {
                    type = types.bool;
                    default = false;
                    description = "是否在 Yazi 中启用通过快捷键打开终端模拟器。";
                  };

                  keybind = mkOption {
                    type = types.either types.str (types.listOf types.str);
                    default = if config.key != null then config.key else "<C-t>";
                    description = "在 Yazi 中唤起终端的快捷键绑定，默认按键为 <C-t>。";
                  };

                  key = mkOption {
                    type = types.nullOr (types.either types.str (types.listOf types.str));
                    default = null;
                    description = "keybind 的别名。";
                  };

                  command = mkOption {
                    type = types.str;
                    default = if config.terminal != null then config.terminal else "";
                    description = "唤起的终端模拟器命令（需用户手动指定）。";
                  };

                  terminal = mkOption {
                    type = types.nullOr types.str;
                    default = null;
                    description = "command 的别名。";
                  };

                  orphan = mkOption {
                    type = types.bool;
                    default = true;
                    description = "是否以独立进程模式启动终端（--orphan），避免阻塞 Yazi。";
                  };
                };
              }
            )
          );
      default = { };
      description = "在 Yazi 中通过快捷键绑定快速调出外部终端模拟器的配置项。";
    };

    terminalKey = mkOption {
      type = types.nullOr (
        types.coercedTo types.str
          (cmd: {
            enable = true;
            command = cmd;
          })
          (
            types.submodule (
              { config, ... }: {
                options = {
                  enable = mkOption {
                    type = types.bool;
                    default = false;
                    description = "是否启用在当前工作目录唤起终端的快捷键绑定（需手动开启）。";
                  };

                  keybind = mkOption {
                    type = types.either types.str (types.listOf types.str);
                    default = if config.key != null then config.key else "<C-t>";
                    description = "在 Yazi 中唤起终端的快捷键绑定，默认按键为 <C-t>。";
                  };

                  key = mkOption {
                    type = types.nullOr (types.either types.str (types.listOf types.str));
                    default = null;
                    description = "keybind 的别名。";
                  };

                  command = mkOption {
                    type = types.str;
                    default = if config.terminal != null then config.terminal else "";
                    description = "唤起的终端模拟器命令（需用户手动指定）。";
                  };

                  terminal = mkOption {
                    type = types.nullOr types.str;
                    default = null;
                    description = "command 的别名。";
                  };

                  orphan = mkOption {
                    type = types.bool;
                    default = true;
                    description = "是否以独立进程模式启动终端（--orphan），避免阻塞 Yazi。";
                  };
                };
              }
            )
          )
      );
      default = null;
      description = "terminalKeybind 的兼容性别名配置项。";
    };

    editor = mkOption {
      type = types.str;
      description = "Yazi 打开文本文件时调用的文本编辑器命令（如 hx、nvim 等，必须显式配置，禁止提供默认 fallback）。";
    };

    videoPlayer = mkOption {
      type = types.nullOr types.str;
      default = null;
      description = "Yazi 播放音视频文件调用的媒体播放器命令。若为 null 或空字符串，则回退至系统默认打开程序 (xdg-open)。";
    };

    themePreset = mkOption {
      type = types.enum [
        "default"
        "catppuccin-mocha"
        "tokyo-night"
        "nord"
      ];
      default = "catppuccin-mocha";
      description = "Yazi 终端文件管理器的开箱即用视觉预设主题配色方案。";
    };

    settings = mkOption {
      type = types.attrsOf types.anything;
      default = { };
      description = "以 Nix 结构化数据编写的 yazi.toml 配置，将与默认预设深度合并。";
    };

    keymap = mkOption {
      type = types.attrsOf types.anything;
      default = { };
      description = "以 Nix 结构化数据编写的 keymap.toml 按键映射配置，将与默认预设深度合并。";
    };

    theme = mkOption {
      type = types.attrsOf types.anything;
      default = { };
      description = "以 Nix 结构化数据编写的 theme.toml 配置，将与选定的预设主题深度合并。";
    };

    vfs = mkOption {
      type = types.attrsOf types.anything;
      default = { };
      description = "以 Nix 结构化数据编写的 vfs.toml 虚拟文件系统连接配置。";
    };

    initLua = mkOption {
      type = types.nullOr (types.either types.path types.lines);
      default = null;
      description = "写入 init.lua 的自定义 Lua 代码字符串或文件路径。";
    };

    plugins = mkOption {
      type = types.attrsOf (types.either types.path types.package);
      default = { };
      description = "自定义 Lua 插件集合，将链接至 yazi/plugins/<name>.yazi。";
    };

    flavors = mkOption {
      type = types.attrsOf (types.either types.path types.package);
      default = { };
      description = "自定义预设视觉风格包集合，将链接至 yazi/flavors/<name>.yazi。";
    };

    extraPackages = mkOption {
      type = types.listOf types.package;
      default = with pkgs; [
        file
        fd
        ripgrep
        fzf
        zoxide
        jq
        chafa
        poppler-utils
        ffmpeg-headless
        resvg
      ];
      description = "注入到 Yazi 运行环境中的命令行工具与文档/多媒体预览依赖列表。";
    };

    sandbox.extraPackages = mkOption {
      type = types.listOf types.package;
      default = [ ];
      example = literalExpression "[ pkgs.neovim ]";
      description = "加入托管应用 Yazi 沙盒 PATH 与闭包的额外命令；自定义 editor 或 videoPlayer 时在此加入对应包。";
    };

    shellIntegration = {
      enableZsh = mkOption {
        type = types.bool;
        default = true;
        description = "是否为 Zsh 启用 Yazi 智能 CWD 路径跳转包装函数 (y / yy)。";
      };

      enableBash = mkOption {
        type = types.bool;
        default = true;
        description = "是否为 Bash 启用 Yazi 智能 CWD 路径跳转包装函数 (y / yy)。";
      };

      enableFish = mkOption {
        type = types.bool;
        default = true;
        description = "是否为 Fish 启用 Yazi 智能 CWD 路径跳转包装函数 (y / yy)。";
      };

      shellWrapperName = mkOption {
        type = types.str;
        default = "y";
        description = "Shell 包装函数的命令名称（默认输入 y 即可在退出时切换工作目录）。";
      };

      enableAliasYy = mkOption {
        type = types.bool;
        default = true;
        description = "是否同时为 Shell 包装函数创建 yy 别名。";
      };
    };

    extraConfig = mkOption {
      type = types.lines;
      default = "";
      description = "追加写入 yazi.toml 的原生纯文本 TOML 配置片段。";
    };

    extraConfigFiles = mkOption {
      type = types.attrsOf types.anything;
      default = { };
      description = "写入 yazi 配置目录的额外自定义配置文件集合。";
    };

    niri = {
      enable = mkOption {
        type = types.bool;
        default = true;
        description = "是否自动联动注册为 Niri 默认文件管理器。";
      };

      keybind = mkOption {
        type = types.str;
        default = "Mod+E";
        description = "在 Niri 中唤起 Yazi 的快捷键绑定（设为空字符串则不注册）。";
      };
    };

    desktopEntry = {
      enable = mkOption {
        type = types.bool;
        default = true;
        description = "是否为 Yazi 注册系统与桌面启动器识别的 yazi.desktop 图形启动项。";
      };
    };

    homeManager = {
      enable = mkOption {
        type = types.bool;
        default = true;
        description = "若系统中启用了 Home Manager，是否自动将 Yazi 配置注入到所有 Home Manager 用户中。";
      };
    };
  };

  config = mkMerge [
    {
      desktop.fileChooser.backends.yazi = mkIf cfg.enable {
        command = [ "${fileChooserEntryPkg}/bin/managed-filechooser" ];
        executableName = "managed-filechooser";
        runtimePackages = cfg.extraPackages ++ cfg.sandbox.extraPackages;
        configFor = _: fileChooserConfig.configDirectory;
        configTarget = "/run/filechooser-config/yazi";
        environment.XDG_CONFIG_HOME = "/run/filechooser-config";
        hostChooser = hostChooserPkg;
        portalChooser = [ "${yaziWrapperPkg}/bin/yazi-wrapper.sh" ];
        capabilities = {
          multiple = true;
          directory = true;
          save = true;
          initialDirectory = true;
        };
        rootPaths = [ finalPackage fileChooserEntryPkg ];
      };
      desktop.fileManager.backends.yazi = {
        command = [ "${finalPackage}/bin/yazi" ];
        executableName = "yazi";
        defaultOpen = {
          desktopName = "Yazi";
          icon = "system-file-manager";
          mimeTypes = "all-regular-files-and-directories";
          command = [ cfg.terminal "-e" "${finalPackage}/bin/yazi" ];
        };
        runtimePackages =
          cfg.extraPackages
          ++ cfg.sandbox.extraPackages
          ++ optional (cfg.editor == "hx") pkgs.helix;
        configFor =
          portalOpen:
          (import ./config.nix {
            inherit pkgs lib;
            inherit cfg portalOpen;
            terminalKeybinds = false;
          }).configDirectory;
        configTarget = "/run/yazi";
        environment.XDG_CONFIG_HOME = "/run";
      };
    }
    (mkIf cfg.enable (mkMerge [
    {
      assertions = [
        {
          assertion = !configBuilder.terminalKeybindEnabled || configBuilder.terminalKeybindCommand != "";
          message = "desktop.fileManager.yazi.terminalKeybind 已启用，但未指定 terminal 终端命令。";
        }
        {
          assertion = cfg.terminal != "";
          message = "desktop.fileManager.yazi: 启用了 Yazi 文件管理器时，必须显式配置终端模拟器 (desktop.fileManager.yazi.terminal)，禁止提供默认 fallback。";
        }
        {
          assertion = cfg.editor != "";
          message = "desktop.fileManager.yazi: 启用了 Yazi 文件管理器时，必须显式配置文本编辑器 (desktop.fileManager.yazi.editor)，禁止提供默认 fallback。";
        }
      ];

      # 1. NixOS 系统级软件包与桌面项安装
      environment.systemPackages = [
        finalPackage
      ]
      ++ cfg.extraPackages;

      # 2. 系统级配置文件部署 (/etc/xdg/yazi/...)
      environment.etc = allEtcFiles;

      # 3. Shell 环境变量与集成函数
      programs.zsh.interactiveShellInit = mkIf cfg.shellIntegration.enableZsh shellWrapperCode;
      programs.bash.interactiveShellInit = mkIf cfg.shellIntegration.enableBash shellWrapperCode;

      # 4. 联动向 Niri 注册默认文件管理器启动命令
      desktop.windowManager.niri =
        mkIf
          (
            config ? desktop
            && config.desktop ? windowManager
            && config.desktop.windowManager ? niri
            && config.desktop.windowManager.niri.enable
            && cfg.niri.enable
          )
          {
            fileManager = {
              enable = mkDefault true;
              command = mkDefault "${cfg.terminal} -e yazi";
              keybind = mkDefault cfg.niri.keybind;
            };
          };

    }

    # 6. Home Manager 自动联动
    (optionalAttrs (options ? home-manager) {
      home-manager = mkIf cfg.homeManager.enable {
        sharedModules = [
          ({ ... }: {
            home.packages = [
              finalPackage
            ]
            ++ cfg.extraPackages;

            xdg.configFile = allHmConfigFiles;

            programs.zsh.initContent = mkIf cfg.shellIntegration.enableZsh shellWrapperCode;
            programs.bash.initExtra = mkIf cfg.shellIntegration.enableBash shellWrapperCode;
          })
        ];
      };
    })
    ]))
  ];
}
