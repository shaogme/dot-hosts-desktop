use managed_filechooser::{
    ManagedChooserOutcome, ManagedChooserRequest, ManagedFileChooser, ManagedSelection,
};
use std::{path::Path, sync::Arc};
use termfilechooser_backend::{
    PipelineOutcome, RequestExecutionError, RequestFuture, RequestPipeline,
};
use termfilechooser_domain::{
    ChoiceSelection, GrantValidatedSelection, GrantVerificationError, GrantVerifier, LocalPath,
    PortalRequest, RequestMode, SelectedFiles, SelectionLimits,
};
use tokio::task::spawn_blocking;

pub(super) struct ManagedPipeline {
    chooser: Arc<ManagedFileChooser>,
    host: Arc<dyn RequestPipeline>,
    limits: SelectionLimits,
}

impl ManagedPipeline {
    pub(super) fn new(
        chooser: ManagedFileChooser,
        host: Arc<dyn RequestPipeline>,
        limits: SelectionLimits,
    ) -> Self {
        Self {
            chooser: Arc::new(chooser),
            host,
            limits,
        }
    }

    fn invocation(request: &PortalRequest) -> ManagedChooserRequest {
        let options = &request.options;
        let initial_path = options
            .current_file
            .as_ref()
            .and_then(|path| path.as_path().parent())
            .or_else(|| options.current_folder.as_ref().map(LocalPath::as_path))
            .and_then(Path::to_str)
            .map(str::to_owned);
        ManagedChooserRequest {
            app_id: request.app_id.clone(),
            multiple: options.multiple,
            directory: options.directory,
            save: request.mode == RequestMode::SaveFile,
            initial_path,
        }
    }
}

impl RequestPipeline for ManagedPipeline {
    fn execute(&self, request: PortalRequest) -> RequestFuture<'_> {
        // A stale or malformed managed ID must never reach the host executor.
        if !ManagedFileChooser::is_managed_app_id(&request.app_id) {
            return self.host.execute(request);
        }
        let chooser = Arc::clone(&self.chooser);
        Box::pin(async move {
            let invocation = Self::invocation(&request);
            let outcome = spawn_blocking(move || chooser.select(invocation))
                .await
                .map_err(|_| RequestExecutionError::ProtocolError)?
                .map_err(|_| RequestExecutionError::GrantDenied)?;
            match outcome {
                ManagedChooserOutcome::Cancelled => Ok(PipelineOutcome::Cancelled),
                ManagedChooserOutcome::Selected(selection) => {
                    VerifiedPaths::bind(&request, selection, self.limits)
                        .map(PipelineOutcome::SelectedGranted)
                        .map_err(|_| RequestExecutionError::GrantDenied)
                }
            }
        })
    }
}

// Only the dispatcher's opaque ManagedSelection can supply grant-checked paths.
pub(super) struct VerifiedPaths<'a> {
    request: &'a PortalRequest,
    paths: Vec<LocalPath>,
}

impl VerifiedPaths<'_> {
    fn bind(
        request: &PortalRequest,
        selection: ManagedSelection,
        limits: SelectionLimits,
    ) -> Result<GrantValidatedSelection, GrantVerificationError> {
        let verifier = VerifiedPaths {
            request,
            paths: selection
                .into_paths()
                .into_iter()
                .map(LocalPath::new)
                .collect(),
        };
        let options = &request.options;
        let files = SelectedFiles {
            paths: verifier.paths.clone(),
            selected_filter: options
                .current_filter
                .clone()
                .or_else(|| options.filters.first().map(|filter| filter.id.clone())),
            choices: options
                .choices
                .iter()
                .map(|choice| ChoiceSelection {
                    id: choice.id.clone(),
                    value: choice
                        .initial_selection
                        .clone()
                        .or_else(|| choice.options.first().map(|option| option.id.clone()))
                        .unwrap_or_default(),
                })
                .collect(),
            writable: (request.mode == RequestMode::OpenFile).then_some(options.writable),
        };
        GrantValidatedSelection::verify(request, files, &verifier, limits)
    }
}

impl GrantVerifier for VerifiedPaths<'_> {
    fn verify_and_map(
        &self,
        request: &PortalRequest,
        candidates: &[LocalPath],
    ) -> Result<Vec<LocalPath>, GrantVerificationError> {
        if request != self.request
            || !candidates
                .iter()
                .map(LocalPath::as_bytes)
                .eq(self.paths.iter().map(LocalPath::as_bytes))
        {
            return Err(GrantVerificationError::Denied);
        }
        Ok(self.paths.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::{ManagedPipeline, VerifiedPaths};
    use managed_filechooser::ManagedFileChooser;
    use std::{fs::canonicalize, sync::Arc};
    use termfilechooser_backend::{
        PipelineOutcome, RequestExecutionError, RequestFuture, RequestPipeline,
    };
    use termfilechooser_domain::{
        GrantVerifier, LocalPath, PortalRequest, RequestId, RequestMode, RequestOptions,
        SelectionLimits,
    };

    struct Host;

    impl RequestPipeline for Host {
        fn execute(&self, request: PortalRequest) -> RequestFuture<'_> {
            assert_eq!(request.app_id, "ordinary.desktop");
            Box::pin(async { Ok(PipelineOutcome::Cancelled) })
        }
    }

    fn request(app_id: &str) -> PortalRequest {
        PortalRequest {
            request_id: RequestId::from_bytes([1; 16]),
            app_id: app_id.to_owned(),
            parent_window: String::new(),
            title: String::new(),
            mode: RequestMode::OpenFile,
            options: RequestOptions {
                accept_label: None,
                modal: false,
                multiple: false,
                directory: false,
                writable: false,
                filters: Vec::new(),
                current_filter: None,
                choices: Vec::new(),
                current_folder: None,
                current_name: None,
                current_file: None,
            },
        }
    }

    #[tokio::test]
    async fn only_unmanaged_requests_reach_host() {
        let registry = canonicalize("src/pipeline/registry.json").unwrap();
        let chooser = ManagedFileChooser::load(registry.to_str().unwrap()).unwrap();
        let pipeline = ManagedPipeline::new(chooser, Arc::new(Host), SelectionLimits::default());
        for id in [
            "managed-app-filechooser-demo-app-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "managed-app-filechooser-demo-app-invalid",
            "managed-app-filechooser-unknown-app-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ] {
            assert!(matches!(
                pipeline.execute(request(id)).await,
                Err(RequestExecutionError::GrantDenied)
            ));
        }
        assert_eq!(
            pipeline.execute(request("ordinary.desktop")).await.unwrap(),
            PipelineOutcome::Cancelled
        );
    }

    #[test]
    fn selection_cannot_be_rebound_or_substituted() {
        let original = request("managed-app-filechooser-demo-app-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
        let verifier = VerifiedPaths {
            request: &original,
            paths: vec![LocalPath::new("/home/app/document")],
        };
        let mut other = original.clone();
        other.request_id = RequestId::from_bytes([2; 16]);
        assert!(verifier.verify_and_map(&original, &verifier.paths).is_ok());
        assert!(verifier.verify_and_map(&other, &verifier.paths).is_err());
        assert!(verifier
            .verify_and_map(&original, &[LocalPath::new("/home/app/./document")])
            .is_err());
    }
}
