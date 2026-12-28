{ pkgs }:
let
  plans =
    id: entries:
    (import (../modules/apps + "/${id}/package.nix") {
      inherit pkgs;
      settings = { inherit entries; };
    }).passthru.plans;
  steam = plans "steam" {
    app.enable = true;
    steam-run.enable = true;
  };
  policy = plan: plan.run.busProxy.policy;
in
assert policy steam.app == policy steam.steam-run;
pkgs.writeText "activation-policies.json" (
  builtins.toJSON {
    firefox = policy (plans "firefox" { app.notifications = "notify"; }).app;
    developer = policy (plans "firefox-developer-edition" { }).app;
    input = policy (plans "onlyoffice" { app.inputMethod = "fcitx-ibus"; }).app;
    steam = policy steam.app;
  }
)
