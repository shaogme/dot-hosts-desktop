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
assert (policy steam.app).inbound.peer.method_calls == (policy steam.steam-run).inbound.peer.method_calls;
assert (policy steam.app).inbound.peer.unicast_signals == (policy steam.steam-run).inbound.peer.unicast_signals;
pkgs.writeText "activation-policies.json" (
  builtins.toJSON {
    firefox = policy (plans "firefox" { app.notifications = "notify"; }).app;
    developer = policy (plans "firefox-developer-edition" { }).app;
    input = policy (plans "onlyoffice" { app.inputMethod = "fcitx-ibus"; }).app;
    steam = policy steam.app;
  }
)
