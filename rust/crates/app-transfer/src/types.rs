use app_safe_fs::FileIdentity;

const CHOOSER_ENVIRONMENT: &[&str] = &[
    "HOME",
    "USER",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XAUTHORITY",
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
    "XDG_CURRENT_DESKTOP",
    "GDK_BACKEND",
    "LANG",
    "LC_ALL",
];

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TransferPurpose {
    Import,
    Export,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum UriClass {
    LocalPath,
    LocalFileUri,
    PortalDocument,
    GrantedPath,
    ExternalUri,
    Argument,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RewriteGrant {
    pub host_path: String,
    pub sandbox_target: String,
    pub is_directory: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RewriteRequest {
    pub argument: String,
    pub working_directory: String,
    pub runtime_directory: String,
    pub grants: Vec<RewriteGrant>,
    pub allowed_schemes: Vec<String>,
    pub allow_ungranted_import: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RewrittenArgument {
    pub original: String,
    pub value: String,
    pub classification: UriClass,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RewriteOutcome {
    Ready(RewrittenArgument),
    ImportRequired(RewrittenArgument),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FileChooserMode {
    File,
    Directory,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileChooserRequest {
    pub purpose: TransferPurpose,
    pub mode: FileChooserMode,
    pub initial_path: String,
    pub environment: Vec<(String, String)>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImportedFile {
    pub descriptor_index: usize,
    pub target_path: String,
    pub display_name: String,
    pub source_path: Option<String>,
    pub source_identity: Option<FileIdentity>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ExportRequest {
    pub source_path: String,
    pub destination_directory: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TransferResult {
    pub purpose: TransferPurpose,
    pub selected_path: Option<String>,
    pub imported_file: Option<ImportedFile>,
    pub cancelled: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PortalDocumentRequest {
    pub runtime_directory: String,
    pub document_path: String,
    pub target_name: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TransferEnvironment {
    approved_values: Vec<(String, String)>,
    omitted_names: Vec<String>,
}

impl TransferEnvironment {
    pub fn filter(inherited: &[(String, String)]) -> Self {
        let mut approved_values = Vec::new();
        let mut omitted_names = Vec::new();
        for name in CHOOSER_ENVIRONMENT {
            if let Some((_, value)) = inherited.iter().find(|(candidate, _)| candidate == name) {
                approved_values.push(((*name).to_owned(), value.clone()));
            } else {
                omitted_names.push((*name).to_owned());
            }
        }
        Self {
            approved_values,
            omitted_names,
        }
    }

    pub fn approved_values(&self) -> &[(String, String)] {
        &self.approved_values
    }

    pub fn omitted_names(&self) -> &[String] {
        &self.omitted_names
    }
}
