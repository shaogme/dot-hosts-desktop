mod pipeline;

use managed_filechooser::ManagedFileChooser;
use pipeline::ManagedPipeline;
use std::{env, error::Error, sync::Arc};
use termfilechooser_backend::RequestPipeline;
use termfilechooser_config::Config;
use termfilechooser_daemon::Daemon;
use termfilechooser_domain::SelectionLimits;
use termfilechooser_logging::init;

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let logger = init()?;
    if env::args_os().nth(1).is_some() {
        return Daemon::run(&logger).await;
    }
    let config = Config::load()?;
    let registry = env::var("TERMFILECHOOSER_MANAGED_CONFIG")
        .unwrap_or_else(|_| "/etc/xdg/termfilechooser-rs/managed.json".to_owned());
    let chooser = ManagedFileChooser::load(&registry)?;
    let limits = SelectionLimits::new(config.max_uri_count(), config.max_path_bytes());
    Daemon::run_with_pipeline_factory(&logger, move |host| {
        Arc::new(ManagedPipeline::new(chooser, host, limits)) as Arc<dyn RequestPipeline>
    })
    .await
}
