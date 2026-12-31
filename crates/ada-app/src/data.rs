//! Startup boundary: only the store crate performs database I/O. No UI fixtures.
use std::path::PathBuf;

use ada_domain::{EventDraft, ExampleAsset, Project, Task, TaskState};
use ada_store::{DATABASE_FILE, ExampleCatalog, ImportReport, LegacyDatabase, Store};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportStatus {
    ExistingDatabase,
    Imported(ImportReport),
    MissingLegacy,
    Failed(String),
    Unavailable,
}

impl std::fmt::Display for ImportStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ExistingDatabase => {
                f.write_str("Not run: ada.db already exists. Historical report unavailable.")
            }
            Self::Imported(r) => write!(
                f,
                "Projects: {} inserted / {} skipped. Tasks: {} inserted / {} skipped.",
                r.projects_inserted, r.projects_skipped, r.tasks_inserted, r.tasks_skipped
            ),
            Self::MissingLegacy => {
                f.write_str("No legacy database found. Started with an empty database.")
            }
            Self::Failed(e) => write!(
                f,
                "Import failed: {e}. Database preserved; automatic retry disabled."
            ),
            Self::Unavailable => f.write_str("Import unavailable: database could not be opened."),
        }
    }
}

/// Owned by the GPUI app entity, including the connection; never shared with workers.
pub struct AppData {
    pub providers: crate::providers::ProviderSettings,
    /// Runtime model ids and metadata cached in `models-cache.json` (see [`crate::models`]).
    pub model_catalog: crate::models::ModelCatalog,
    pub data_dir: PathBuf,
    pub database_path: PathBuf,
    /// Per-project locks for this data folder (legacy `locks`): the snapshot reads the
    /// holder of each project and the shell takes its own while it has a task open.
    pub locks: crate::locks::Locks,
    pub store: Option<Store>,
    pub schema_version: Option<i64>,
    pub projects: Vec<Project>,
    pub tasks: Vec<Task>,
    pub pipelines: Vec<crate::pipeline::PipelineRun>,
    pub catalog: ExampleCatalog,
    pub import: ImportStatus,
    pub notices: Vec<String>,
    /// The `app.settings` document over the defaults (see [`crate::settings`]). `provider` and
    /// `model` here are only a mirror: [`Self::effective_settings`] is what the views get.
    pub settings: serde_json::Map<String, serde_json::Value>,
    /// Whether a settings document has been saved yet (false means "defaults").
    pub settings_stored: bool,
    /// The right-hand dock: stored under the legacy `panel.state` settings key.
    pub panel: crate::panel::PanelState,
    /// Whether `panel.state` was ever stored (false on a fresh install: the views then open their
    /// default panel instead of showing a collapsed rail).
    pub panel_stored: bool,
    /// The left sidebar's width and fold (`shell.layout`).
    pub layout: crate::panel::Layout,
    /// The last Builder backend check or configure (see [`crate::builder::backend`]); `None`
    /// until the first one ends. A reload keeps it.
    pub backend: Option<crate::builder::backend::Status>,
    /// The last platform/engine/toolchain/agent/REA detection probe (see [`crate::detection`]);
    /// `None` until the startup worker thread ends. A reload keeps it.
    pub detection: Option<crate::detection::Detection>,
    /// The newest Builder runs of every project, newest first (stored in the historical run
    /// tables); read at start-up and again whenever a run starts or ends.
    pub runs: Vec<ada_store::BuilderRun>,
    /// The run shown for each project (by project id): the one in flight or the last to end this
    /// launch, with the agent's messages. A reload keeps it.
    pub live_runs: std::collections::BTreeMap<String, crate::builder::runs::Live>,
    /// The last `builder.start` refusal per project (by project id): the message the Builder
    /// panel shows until the next start/cancel or a real run. A reload keeps it.
    pub live_rejects: std::collections::BTreeMap<String, String>,
    /// The last result of each integration check (see [`crate::integrations`]); a check replaces
    /// its id's entry, a reload keeps them all.
    pub integrations: std::collections::BTreeMap<String, crate::integrations::Check>,
    /// The installed plugins as the snapshot's `plugins` list carries them (see
    /// [`crate::plugins::panel`]): the rail reads titles, icons and tones from here. The shell
    /// refreshes it from its supervisor with [`Self::refresh_plugins`]; a reload leaves it alone
    /// because the plugin store is a different file.
    pub plugins: Vec<crate::plugins::panel::Summary>,
    /// The last read-only Docker probe result (see [`crate::workspace::probe_docker`]); `None`
    /// until the startup background probe finishes.
    pub docker: Option<crate::workspace::DockerStatus>,
    /// The latest specialist `RuntimeHealth` entries by runtime id (see [`crate::health`]).
    pub runtime_health: serde_json::Map<String, serde_json::Value>,
    /// The latest provider quota rows from `ada.quotas.probe` (used by `snapshot.usage.quotas`).
    pub quotas: Vec<serde_json::Value>,
}

impl AppData {
    /// Startup with an explicit data path and the configured OS keyring backend.
    /// Tests must use `load_with_keyring` to avoid reading OS credentials.
    pub fn load(data_dir: PathBuf) -> Self {
        Self::load_with_providers(data_dir, crate::providers::ProviderSettings::from_env())
    }

    pub fn load_with_keyring(
        data_dir: PathBuf,
        keyring: Box<dyn ada_store::Keyring>,
        backend: crate::providers::KeyringBackend,
    ) -> Self {
        Self::load_with_providers(
            data_dir,
            crate::providers::ProviderSettings::new(Ok(keyring), backend),
        )
    }

    pub fn load_with_providers(
        data_dir: PathBuf,
        providers: crate::providers::ProviderSettings,
    ) -> Self {
        let database_path = data_dir.join(DATABASE_FILE);
        let existed = database_path.exists();
        let locks = crate::locks::Locks::new(&data_dir);
        let model_catalog = crate::models::ModelCatalog::load(&data_dir);
        let mut data = Self {
            providers,
            model_catalog,
            data_dir,
            database_path,
            locks,
            store: None,
            schema_version: None,
            projects: Vec::new(),
            tasks: Vec::new(),
            pipelines: Vec::new(),
            catalog: ExampleCatalog::empty(),
            import: ImportStatus::Unavailable,
            notices: Vec::new(),
            settings: match crate::settings::defaults() {
                serde_json::Value::Object(map) => map,
                _ => serde_json::Map::new(),
            },
            settings_stored: false,
            panel: crate::panel::PanelState::default(),
            panel_stored: false,
            layout: crate::panel::Layout::default(),
            backend: None,
            detection: None,
            runs: Vec::new(),
            live_runs: std::collections::BTreeMap::new(),
            live_rejects: std::collections::BTreeMap::new(),
            integrations: std::collections::BTreeMap::new(),
            plugins: Vec::new(),
            docker: None,
            runtime_health: serde_json::Map::new(),
            quotas: Vec::new(),
        };
        match Store::open(&data.database_path) {
            Ok(store) => {
                data.import = if existed {
                    ImportStatus::ExistingDatabase
                } else {
                    let legacy = data.data_dir.join("rea-harness.db");
                    if legacy.exists() {
                        match LegacyDatabase::open_read_only(&legacy)
                            .and_then(|db| db.import_into(&store))
                        {
                            Ok(report) => ImportStatus::Imported(report),
                            Err(error) => ImportStatus::Failed(error.to_string()),
                        }
                    } else {
                        ImportStatus::MissingLegacy
                    }
                };
                if let ImportStatus::Failed(_) = &data.import {
                    data.notices.push(data.import.to_string());
                }
                // Conversations and events live in the legacy checkpoints. Import them once per
                // task, also for a database that already existed before this import existed: the
                // importer skips any task that already has messages or events.
                let legacy_path = data.data_dir.join("rea-harness.db");
                if legacy_path.exists() {
                    match LegacyDatabase::open_read_only(&legacy_path)
                        .and_then(|db| db.import_conversations(&store))
                    {
                        Ok(report)
                            if report.messages_inserted > 0 || report.events_inserted > 0 =>
                        {
                            data.notices.push(format!(
                                "Legacy conversation imported: {} messages, {} events",
                                report.messages_inserted, report.events_inserted
                            ));
                        }
                        Ok(_) => {}
                        Err(error) => data
                            .notices
                            .push(format!("Legacy conversation import: {error}")),
                    }
                }
                // Agent processes of an earlier launch died with it: a run left `running` is not.
                if let Err(error) = store.builder_runs().interrupt_running(
                    crate::builder::runs::now_ms(),
                    crate::builder::runs::INTERRUPTED,
                ) {
                    data.notices.push(format!("Builder runs: {error}"));
                }
                if let Err(error) = crate::pipeline::recover(&store) {
                    data.notices.push(format!("App pipelines: {error}"));
                }
                // A launch owns every live task: any turn left pending, running, waiting or
                // stopped belonged to a process that is gone. `awaiting-user` stays open for the
                // user to continue the conversation.
                if let Err(error) = Self::recover_orphan_tasks(&store) {
                    data.notices.push(format!("Tasks: {error}"));
                }
                data.read_store(&store);
                data.store = Some(store);
            }
            Err(e) => data
                .notices
                .push(format!("Cannot open {}: {e}", data.database_path.display())),
        }
        data.read_manifest();
        data.update_keyring_notice();
        data
    }

    /// Marks the tasks a dead process left live as `interrupted`, each in the same transaction
    /// as its `task.interrupted` event. Only runs at app start-up, never on a reload.
    fn recover_orphan_tasks(store: &Store) -> Result<usize, ada_store::StoreError> {
        let now = crate::builder::runs::now_ms();
        let mut recovered = 0;
        for project in store.projects().list()? {
            for mut task in store.tasks().list_for_project(&project.id)? {
                let from = task.state;
                if !matches!(
                    from,
                    TaskState::Pending
                        | TaskState::Running
                        | TaskState::Waiting
                        | TaskState::Stopped
                ) {
                    continue;
                }
                let at = now.max(task.created_at).max(task.updated_at);
                task.state = TaskState::Interrupted;
                task.updated_at = at;
                let event = EventDraft {
                    task_id: task.id.clone(),
                    at,
                    kind: "task.interrupted".into(),
                    summary: "Task interrupted: the app closed before the turn finished".into(),
                    payload: serde_json::json!({ "from": from.as_str() }),
                };
                match store
                    .tasks()
                    .update_with_message_event(&task, from, None, &event)
                {
                    Ok(()) => recovered += 1,
                    // Another writer changed it between the read and the write: the row is no
                    // longer the live state we observed, so it is left for its owner.
                    Err(ada_store::StoreError::Conflict { .. }) => {}
                    Err(error) => return Err(error),
                }
            }
        }
        Ok(recovered)
    }

    /// Schema version, projects and their tasks, read from an open store.
    fn read_store(&mut self, store: &Store) {
        if let Err(error) = self.providers.load_selection(store) {
            self.notices.push(format!(
                "Provider settings: {error}; using OpenRouter default."
            ));
        }
        match crate::settings::load(store) {
            Ok(loaded) => {
                self.settings = loaded.doc;
                self.settings_stored = loaded.stored;
                self.notices.extend(loaded.notice);
            }
            Err(error) => self.notices.push(format!("Settings: {error}")),
        }
        self.providers.refresh_presence_for(&self.settings);
        match crate::panel::PanelState::stored(store) {
            Ok(stored) => {
                self.panel_stored = stored.is_some();
                self.panel = stored.unwrap_or_default();
            }
            Err(error) => self.notices.push(format!("Panel state: {error}")),
        }
        match crate::panel::Layout::load(store) {
            Ok(layout) => self.layout = layout,
            Err(error) => self.notices.push(format!("Layout: {error}")),
        }
        match store.schema_version() {
            Ok(version) => self.schema_version = Some(version),
            Err(e) => self.notices.push(format!("Schema: {e}")),
        }
        match store.builder_runs().recent_runs(crate::builder::runs::RUNS_LIMIT) {
            Ok(runs) => self.runs = runs,
            Err(error) => self.notices.push(format!("Builder runs: {error}")),
        }
        match crate::pipeline::latest(store) {
            Ok(runs) => self.pipelines = runs,
            Err(error) => self.notices.push(format!("App pipelines: {error}")),
        }
        match store.projects().list() {
            Ok(projects) => {
                for project in &projects {
                    match store.tasks().list_for_project(&project.id) {
                        Ok(tasks) => self.tasks.extend(tasks),
                        Err(e) => self
                            .notices
                            .push(format!("Tasks for {}: {e}", project.name)),
                    }
                }
                self.projects = projects;
            }
            Err(e) => self.notices.push(format!("Projects: {e}")),
        }
    }

    /// The examples manifest, read in place.
    fn read_manifest(&mut self) {
        if !ada_store::examples_manifest_path(&self.data_dir).exists() {
            self.notices
                .push("Missing examples/manifest.json. No assets loaded.".into());
        }
        match ada_store::read_examples(&self.data_dir) {
            Ok(catalog) => {
                if catalog.skipped > 0 {
                    self.notices.push(format!(
                        "Manifest: {} malformed assets skipped.",
                        catalog.skipped
                    ));
                }
                self.catalog = catalog;
            }
            Err(e) => self
                .notices
                .push(format!("Manifest could not be loaded: {e}")),
        }
    }

    /// Re-reads projects, tasks, schema and the manifest. The store stays open and the legacy
    /// database is never re-imported; this launch's import status is kept.
    pub fn reload(&mut self) {
        self.notices.clear();
        if let ImportStatus::Failed(_) = &self.import {
            self.notices.push(self.import.to_string());
        }
        self.projects.clear();
        self.tasks.clear();
        self.schema_version = None;
        self.catalog = ExampleCatalog::empty();
        match self.store.take() {
            Some(store) => {
                self.read_store(&store);
                self.store = Some(store);
            }
            None => self.notices.push(format!(
                "Cannot open {}: the database was unavailable at startup.",
                self.database_path.display()
            )),
        }
        self.read_manifest();
        self.providers.refresh_presence_for(&self.settings);
        self.model_catalog = crate::models::ModelCatalog::load(&self.data_dir);
        self.providers.selected =
            crate::pair::effective_selection_pair(&self.providers.selected, &self.model_catalog);
        self.update_keyring_notice();
    }

    /// Loads the data a reload needs from a read-only database connection plus the manifest,
    /// model cache and keyring presence. Meant to run on a worker thread so the shell thread
    /// never does the database, file-system or keyring I/O.
    pub(crate) fn stage_reload(
        database_path: &std::path::Path,
        data_dir: &std::path::Path,
        keyring: Result<std::sync::Arc<dyn ada_store::Keyring>, ada_store::KeyringError>,
        backend: crate::providers::KeyringBackend,
    ) -> StagedReload {
        let mut notices = Vec::new();
        let mut staged = StagedReload {
            settings: None,
            settings_stored: false,
            panel: None,
            panel_stored: false,
            layout: None,
            schema_version: None,
            runs: None,
            pipelines: None,
            projects: Vec::new(),
            tasks: Vec::new(),
            catalog: ExampleCatalog::empty(),
            notices: Vec::new(),
            model_catalog: crate::models::ModelCatalog::load(data_dir),
            selection: crate::providers::ProviderSelection::default(),
            presence: None,
            cli_sessions: crate::providers::CliSessions::default(),
        };
        let presence_settings = match ada_store::Store::open_read_only(database_path) {
            Ok(store) => {
                match crate::settings::load(&store) {
                    Ok(loaded) => {
                        staged.settings = Some(loaded.doc);
                        staged.settings_stored = loaded.stored;
                        if let Some(notice) = loaded.notice {
                            notices.push(notice);
                        }
                    }
                    Err(error) => notices.push(format!("Settings: {error}")),
                }
                match crate::providers::selection_for_store(&store) {
                    Ok(selection) => staged.selection = selection,
                    Err(error) => notices.push(format!(
                        "Provider settings: {error}; using OpenRouter default."
                    )),
                }
                match crate::panel::PanelState::stored(&store) {
                    Ok(stored) => {
                        staged.panel_stored = stored.is_some();
                        staged.panel = Some(stored.unwrap_or_default());
                    }
                    Err(error) => notices.push(format!("Panel state: {error}")),
                }
                match crate::panel::Layout::load(&store) {
                    Ok(layout) => staged.layout = Some(layout),
                    Err(error) => notices.push(format!("Layout: {error}")),
                }
                match store.schema_version() {
                    Ok(version) => staged.schema_version = Some(version),
                    Err(error) => notices.push(format!("Schema: {error}")),
                }
                match store
                    .builder_runs()
                    .recent_runs(crate::builder::runs::RUNS_LIMIT)
                {
                    Ok(runs) => staged.runs = Some(runs),
                    Err(error) => notices.push(format!("Builder runs: {error}")),
                }
                match crate::pipeline::latest(&store) {
                    Ok(runs) => staged.pipelines = Some(runs),
                    Err(error) => notices.push(format!("App pipelines: {error}")),
                }
                match store.projects().list() {
                    Ok(projects) => {
                        for project in &projects {
                            match store.tasks().list_for_project(&project.id) {
                                Ok(tasks) => staged.tasks.extend(tasks),
                                Err(error) => notices
                                    .push(format!("Tasks for {}: {error}", project.name)),
                            }
                        }
                        staged.projects = projects;
                    }
                    Err(error) => notices.push(format!("Projects: {error}")),
                }
                staged.settings.clone().unwrap_or_default()
            }
            Err(_) => {
                notices.push(format!(
                    "Cannot open {}: the database was unavailable at startup.",
                    database_path.display()
                ));
                serde_json::Map::new()
            }
        };
        if !ada_store::examples_manifest_path(data_dir).exists() {
            notices.push("Missing examples/manifest.json. No assets loaded.".into());
        }
        match ada_store::read_examples(data_dir) {
            Ok(catalog) => {
                if catalog.skipped > 0 {
                    notices.push(format!(
                        "Manifest: {} malformed assets skipped.",
                        catalog.skipped
                    ));
                }
                staged.catalog = catalog;
            }
            Err(error) => notices.push(format!("Manifest could not be loaded: {error}")),
        }
        staged.presence = Some(crate::providers::presence_snapshot(
            keyring,
            crate::providers::KeyringStatus {
                backend,
                available: false,
                error: None,
            },
            &presence_settings,
        ));
        // Bounded, local, non-secret CLI route probe (OpenCode --version); this runs on the
        // reload worker thread, never in the render/snapshot path.
        staged.cli_sessions = crate::providers::probe_cli_sessions();
        staged.notices = notices;
        staged
    }

    /// Applies the staged reload on the shell thread: only moves already-read values into place
    /// and refreshes the notices. All I/O happened in [`Self::stage_reload`].
    pub(crate) fn apply_reload(&mut self, staged: StagedReload) {
        let previous_settings = self.settings.clone();
        let previous_selected = self.providers.selected.clone();
        let previous_pairs = pair_map(&self.projects, &self.tasks);
        let settings_changed = staged.settings.is_some();
        self.notices.clear();
        if let ImportStatus::Failed(_) = &self.import {
            self.notices.push(self.import.to_string());
        }
        self.notices.extend(staged.notices);
        self.projects = staged.projects;
        self.tasks = staged.tasks;
        self.schema_version = staged.schema_version;
        self.catalog = staged.catalog;
        if let Some(settings) = staged.settings {
            self.settings = settings;
            self.settings_stored = staged.settings_stored;
        }
        if let Some(panel) = staged.panel {
            self.panel = panel;
            self.panel_stored = staged.panel_stored;
        }
        if let Some(layout) = staged.layout {
            self.layout = layout;
        }
        if let Some(runs) = staged.runs {
            self.runs = runs;
        }
        if let Some(pipelines) = staged.pipelines {
            self.pipelines = pipelines;
        }
        self.model_catalog = staged.model_catalog;
        self.providers.selected =
            crate::pair::effective_selection_pair(&staged.selection, &self.model_catalog);
        if let Some(presence) = staged.presence {
            self.providers.status = presence.status;
            self.providers.presence = presence.presence;
            self.providers.secrets = presence.secrets;
        }
        self.providers.apply_cli_sessions(staged.cli_sessions);
        self.providers.retain_credential_facts_for_presence();
        if settings_changed {
            self.providers
                .invalidate_for_settings(&previous_settings, &self.settings);
        }
        if previous_selected.provider != self.providers.selected.provider
            || previous_selected.model != self.providers.selected.model
        {
            let next_provider = self.providers.selected.provider.clone();
            self.providers
                .invalidate_credential(&previous_selected.provider);
            self.providers.invalidate_credential(&next_provider);
        }
        let next_pairs = pair_map(&self.projects, &self.tasks);
        for (id, (previous_provider, previous_model)) in &previous_pairs {
            if let Some((next_provider, next_model)) = next_pairs.get(id)
                && (previous_provider != next_provider || previous_model != next_model)
            {
                self.providers.invalidate_credential(previous_provider);
                self.providers.invalidate_credential(next_provider);
            }
        }
        self.update_keyring_notice();
    }

    /// Reuse the existing notice surface so startup failures are visible before Settings UI lands.
    fn update_keyring_notice(&mut self) {
        self.notices
            .retain(|notice| !notice.starts_with("Provider keyring: "));
        if let Some(error) = &self.providers.status.error {
            self.notices.push(format!("Provider keyring: {error}"));
        }
    }

    /// The settings the views see: the stored document with the provider backend's selection.
    pub fn effective_settings(&self) -> serde_json::Value {
        crate::settings::effective(&self.settings, &self.providers.selected)
    }

    /// Re-reads the snapshot's `plugins` list from the shell's supervisor and says whether it
    /// changed (the shell then sends the `plugins` event). No supervisor leaves the list alone; a
    /// store that cannot be read keeps the previous list instead of emptying the rail.
    pub fn refresh_plugins(
        &mut self,
        supervisor: Option<&crate::plugins::runtime::Supervisor>,
    ) -> bool {
        let Some(supervisor) = supervisor else {
            return false;
        };
        match crate::plugins::panel::summaries(supervisor.store()) {
            Ok(list) if list != self.plugins => {
                self.plugins = list;
                true
            }
            _ => false,
        }
    }

    /// Shared dispatch for host posts, retaining the existing project/task commands.
    pub fn run_command(
        &mut self,
        action: &str,
        data: serde_json::Value,
    ) -> Result<crate::commands::Outcome, crate::commands::CommandError> {
        let store = self.store.as_ref().ok_or_else(|| {
            crate::commands::CommandError::Rejected(
                "the database is unavailable, so nothing can be saved".into(),
            )
        })?;
        if crate::settings::is_command(action) {
            let env = crate::commands::Env::live(&self.data_dir)?;
            let previous_settings = self.settings.clone();
            let (outcome, doc) = crate::settings::run_with_catalog(
                store,
                &env,
                &self.providers.selected,
                action,
                data,
                Some(&self.model_catalog),
            )?;
            let selected = crate::providers::ProviderSelection {
                provider: doc["provider"].as_str().unwrap_or("").into(),
                model: doc["model"].as_str().unwrap_or("").into(),
            };
            self.providers.selected =
                crate::pair::effective_selection_pair(&selected, &self.model_catalog);
            self.settings = doc;
            self.settings_stored = true;
            self.providers
                .invalidate_for_settings(&previous_settings, &self.settings);
            self.providers.refresh_presence_for(&self.settings);
            self.update_keyring_notice();
            Ok(outcome)
        } else if action == crate::setup::SETUP_COMPLETE {
            let plugin_providers: Vec<String> = self
                .plugins
                .iter()
                .filter(|plugin| plugin.enabled)
                .flat_map(|plugin| {
                    plugin.provider_adapters.iter().filter_map(|adapter| {
                        adapter
                            .get("id")
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_owned)
                    })
                })
                .collect();
            let previous_settings = self.settings.clone();
            let (outcome, doc) = crate::setup::complete(
                store,
                &crate::commands::Env::live(&self.data_dir)?,
                &self.providers.selected,
                &self.providers.presence,
                &self.model_catalog,
                &plugin_providers,
                &|binary| self.providers.cli_ready_for(binary),
            )?;
            self.settings = doc;
            self.settings_stored = true;
            self.providers.selected =
                crate::pair::effective_selection_pair(&self.providers.selected, &self.model_catalog);
            self.providers
                .invalidate_for_settings(&previous_settings, &self.settings);
            self.providers.refresh_presence_for(&self.settings);
            self.update_keyring_notice();
            Ok(outcome)
        } else if crate::providers::is_command(action) {
            let command = crate::providers::ProviderCommand::parse(action, data)?;
            let result = self.providers.execute(
                store,
                &crate::commands::Env::live(&self.data_dir)?,
                command,
            );
            self.update_keyring_notice();
            result
        } else {
            crate::commands::run(store, &self.data_dir, action, data)
        }
    }
}

/// Raw `(provider, model)` pair per project and task, used to invalidate credential state when a
/// provider/model changes.
fn pair_map(
    projects: &[Project],
    tasks: &[Task],
) -> std::collections::BTreeMap<String, (String, String)> {
    let mut map = std::collections::BTreeMap::new();
    let project_provider: std::collections::BTreeMap<&str, &str> = projects
        .iter()
        .map(|project| (project.id.as_str(), project.provider.as_str()))
        .collect();
    for project in projects {
        map.insert(
            format!("p:{}", project.id.as_str()),
            (project.provider.as_str().to_owned(), project.model.clone()),
        );
    }
    for task in tasks {
        let provider = task
            .provider
            .as_ref()
            .map(|provider| provider.as_str())
            .filter(|provider| !provider.trim().is_empty())
            .or_else(|| project_provider.get(task.project_id.as_str()).copied())
            .unwrap_or("")
            .to_owned();
        map.insert(
            format!("t:{}", task.id.as_str()),
            (provider, task.model.clone()),
        );
    }
    map
}

/// Everything a background reload read; applied on the shell thread by [`AppData::apply_reload`].
pub(crate) struct StagedReload {
    pub(crate) settings: Option<serde_json::Map<String, serde_json::Value>>,
    pub(crate) settings_stored: bool,
    pub(crate) panel: Option<crate::panel::PanelState>,
    pub(crate) panel_stored: bool,
    pub(crate) layout: Option<crate::panel::Layout>,
    pub(crate) schema_version: Option<i64>,
    pub(crate) runs: Option<Vec<ada_store::BuilderRun>>,
    pub(crate) pipelines: Option<Vec<crate::pipeline::PipelineRun>>,
    pub(crate) projects: Vec<Project>,
    pub(crate) tasks: Vec<Task>,
    pub(crate) catalog: ExampleCatalog,
    pub(crate) notices: Vec<String>,
    pub(crate) model_catalog: crate::models::ModelCatalog,
    pub(crate) selection: crate::providers::ProviderSelection,
    pub(crate) presence: Option<crate::providers::PresenceSnapshot>,
    pub(crate) cli_sessions: crate::providers::CliSessions,
}

/// One worker result together with the request sequence it answers, so callbacks queued by a
/// mutation wait for a reload that started after it.
pub(crate) struct ReloadOutcome {
    pub(crate) seq: u64,
    pub(crate) staged: StagedReload,
}

/// Exact section/kind filters and a case-insensitive search across displayed fields.
pub fn filter_assets(
    assets: &[ExampleAsset],
    query: &str,
    section: Option<&str>,
    kind: Option<&str>,
) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    assets
        .iter()
        .enumerate()
        .filter(|(_, a)| {
            section.is_none_or(|s| a.section == s)
                && kind.is_none_or(|k| a.kind == k)
                && (query.is_empty()
                    || [
                        &a.title,
                        &a.section,
                        &a.kind,
                        &a.status,
                        a.model.as_deref().unwrap_or(""),
                    ]
                    .iter()
                    .any(|s| s.to_lowercase().contains(&query)))
        })
        .map(|(i, _)| i)
        .collect()
}
