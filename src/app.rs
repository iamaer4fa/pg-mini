use egui::{CentralPanel, Color32, RichText, SidePanel, TopBottomPanel};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use crate::activity::ActivitySnapshot;
use crate::config::ConfigManager;
use crate::db::{DbRequest, DbResponse, DbWorker};
use crate::ha::provisioning::HaProvisioningWizard;
use crate::ha::{
    HaEventSeverity, HaNode, HaNodeStatus, HaStatusChange, NodeRole, ReplicationStatus,
};
use crate::models::{
    AppConfig, CellValue, ColumnItem, ConfirmAction, ConfirmDialogState, DatabaseItem,
    DbObjectKind, DbObjectRef, EditableCell, QueryResult, RoleItem, TableItem,
};
use crate::sql_safety::{is_explain_analyze, sql_requires_review};
use crate::system_stats::SystemStatsSnapshot;
use crate::ui::activity_view::render_activity_view;
use crate::ui::backup_restore::{BackupRestoreAction, BackupRestoreDialog};
use crate::ui::columns_view::{ColumnsViewAction, render_columns_view};
use crate::ui::connection_modal::{ConnectionModal, ConnectionModalAction};
use crate::ui::data_table::{DataTableAction, DataTableState, export_to_csv, render_data_table};
use crate::ui::dialogs::{AddColumnModal, CreateTableModal, ObjectDdlModal, render_confirm_dialog};
use crate::ui::ha_overview::{HaNodeTab, HaOverviewAction, render_ha_overview};
use crate::ui::ha_provisioning::render_ha_provisioning;
use crate::ui::roles::{RolesAction, RolesViewState};
use crate::ui::sidebar::{Sidebar, SidebarAction};
use crate::ui::sql_editor::{SqlEditor, SqlEditorAction};
use crate::ui::system_stats::render_system_stats_view;
use crate::ui::theme::{setup_custom_fonts, setup_custom_theme};
use crate::update;

#[derive(PartialEq)]
pub enum ActiveTab {
    TableView,
    SqlEditor,
    SchemaView,
    Roles,
    Activity,
    SystemStats,
    HaOverview,
}

pub struct Toast {
    pub message: String,
    pub created_at: Instant,
    pub is_error: bool,
}

struct ConnectedServer {
    config: crate::models::ConnectionConfig,
    worker: DbWorker,
    current_db: String,
    host_port: String,
    is_busy: bool,
    transaction_open: bool,
    ha_status: Option<HaNodeStatus>,
    ha_error: Option<String>,
    ha_status_pending: bool,
    ha_last_updated: Option<Instant>,
}

#[derive(Clone, Default)]
struct HaNodeSnapshot {
    status: Option<HaNodeStatus>,
    error: Option<String>,
    last_updated: Option<Instant>,
    is_connected: bool,
}

pub struct PgMiniApp {
    config: AppConfig,
    db_worker: DbWorker,
    connected_servers: Vec<ConnectedServer>,
    active_connection: Option<crate::models::ConnectionConfig>,
    pending_connection: Option<crate::models::ConnectionConfig>,

    // Connection state
    is_connected: bool,
    is_busy: bool,
    sql_query_running: bool,
    active_sql_query_id: Option<u64>,
    next_sql_query_id: u64,
    transaction_open: bool,
    close_transaction_warning: bool,
    allow_close_after_transaction_warning: bool,
    close_backup_restore_warning: bool,
    current_db: String,
    host_port: String,
    connection_modal: ConnectionModal,

    // Data
    databases: Vec<DatabaseItem>,
    tables: Vec<TableItem>,
    selected_table: Option<(String, String)>, // (schema, table_name)
    current_table_data: Option<QueryResult>,
    table_data_state: DataTableState,
    current_columns: Vec<ColumnItem>,
    roles: Vec<RoleItem>,
    roles_view: RolesViewState,
    activity_snapshot: Option<ActivitySnapshot>,
    activity_updated_at: Option<Instant>,
    activity_last_requested: Option<Instant>,
    system_stats_snapshot: Option<SystemStatsSnapshot>,
    system_stats_updated_at: Option<Instant>,
    active_ha_status: Option<HaNodeStatus>,
    active_ha_error: Option<String>,
    active_ha_status_pending: bool,
    active_ha_last_updated: Option<Instant>,
    ha_last_requested: Option<Instant>,
    ha_new_cluster_name: String,
    ha_selected_connection: Option<String>,
    ha_events: VecDeque<HaStatusChange>,
    ha_node_cache: HashMap<String, HaNodeSnapshot>,
    ha_node_tabs: HashMap<String, HaNodeTab>,
    ha_node_config_drafts: HashMap<String, crate::models::ConnectionConfig>,
    ha_provisioning: HaProvisioningWizard,
    sql_editor: SqlEditor,
    last_query_result: Option<Result<QueryResult, String>>,

    // Modals
    add_column_modal: AddColumnModal,
    create_table_modal: CreateTableModal,
    object_ddl_modal: ObjectDdlModal,
    backup_restore_dialog: BackupRestoreDialog,
    confirm_dialog: ConfirmDialogState,
    rename_object: Option<DbObjectRef>,
    rename_object_name: String,

    // UI State
    active_tab: ActiveTab,
    sidebar: Sidebar,
    toast: Option<Toast>,
    insert_error_details: Option<String>,
    show_insert_error_details: bool,
    show_about: bool,
    update_check_receiver: Option<Receiver<Option<crate::models::UpdateInfo>>>,
}

impl PgMiniApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let config = ConfigManager::load();
        let update_check_receiver = if config.check_for_updates {
            Some(update::spawn_update_check(config.clone(), true))
        } else {
            None
        };

        setup_custom_fonts(&cc.egui_ctx);
        setup_custom_theme(&cc.egui_ctx, config.dark_mode);

        let initial_cfg = config
            .saved_connections
            .iter()
            .find(|c| Some(&c.id) == config.last_connection_id.as_ref())
            .cloned()
            .unwrap_or_else(|| {
                config
                    .saved_connections
                    .first()
                    .cloned()
                    .unwrap_or_default()
            });

        let connection_modal = ConnectionModal::new(initial_cfg);
        let mut sql_editor = SqlEditor::default();
        sql_editor.history = config.query_history.clone();

        Self {
            config,
            db_worker: DbWorker::new(),
            connected_servers: Vec::new(),
            active_connection: None,
            pending_connection: None,
            is_connected: false,
            is_busy: false,
            sql_query_running: false,
            active_sql_query_id: None,
            next_sql_query_id: 1,
            transaction_open: false,
            close_transaction_warning: false,
            allow_close_after_transaction_warning: false,
            close_backup_restore_warning: false,
            current_db: String::new(),
            host_port: String::new(),
            connection_modal,
            databases: Vec::new(),
            tables: Vec::new(),
            selected_table: None,
            current_table_data: None,
            table_data_state: DataTableState::default(),
            current_columns: Vec::new(),
            roles: Vec::new(),
            roles_view: RolesViewState::default(),
            activity_snapshot: None,
            activity_updated_at: None,
            activity_last_requested: None,
            system_stats_snapshot: None,
            system_stats_updated_at: None,
            active_ha_status: None,
            active_ha_error: None,
            active_ha_status_pending: false,
            active_ha_last_updated: None,
            ha_last_requested: None,
            ha_new_cluster_name: String::new(),
            ha_selected_connection: None,
            ha_events: VecDeque::new(),
            ha_node_cache: HashMap::new(),
            ha_node_tabs: HashMap::new(),
            ha_node_config_drafts: HashMap::new(),
            ha_provisioning: HaProvisioningWizard::default(),
            sql_editor,
            last_query_result: None,
            add_column_modal: AddColumnModal::default(),
            create_table_modal: CreateTableModal::default(),
            object_ddl_modal: ObjectDdlModal::default(),
            backup_restore_dialog: BackupRestoreDialog::default(),
            confirm_dialog: ConfirmDialogState::default(),
            rename_object: None,
            rename_object_name: String::new(),
            active_tab: ActiveTab::SqlEditor,
            sidebar: Sidebar::default(),
            toast: None,
            insert_error_details: None,
            show_insert_error_details: false,
            show_about: false,
            update_check_receiver,
        }
    }

    fn poll_update_check(&mut self, ctx: &egui::Context) {
        let result = match &self.update_check_receiver {
            Some(receiver) => receiver.try_recv(),
            None => return,
        };

        match result {
            Ok(Some(update_info)) => {
                self.config.last_update_check = update_info.checked_at.clone();
                self.config.update_info = Some(update_info);
                self.update_check_receiver = None;
                ctx.request_repaint();
            }
            Ok(None) | Err(TryRecvError::Disconnected) => {
                self.update_check_receiver = None;
            }
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(Duration::from_millis(250));
            }
        }
    }

    fn show_toast(&mut self, message: impl Into<String>, is_error: bool) {
        self.toast = Some(Toast {
            message: message.into(),
            created_at: Instant::now(),
            is_error,
        });
    }

    fn queue_sql_execution(&mut self, sql: String, read_only: bool) {
        if sql_requires_review(&sql) {
            let risk = if is_explain_analyze(&sql) {
                "EXPLAIN ANALYZE executes the statement and can modify data or cause other statement side effects. Review both its cost and effects."
            } else {
                "Review this SQL carefully. This command may modify data or database objects."
            };
            let target = self
                .active_connection
                .as_ref()
                .map(|connection| {
                    format!(
                        "{} — {} / {}",
                        connection.name, self.host_port, self.current_db
                    )
                })
                .unwrap_or_else(|| format!("{} / {}", self.host_port, self.current_db));
            self.confirm_dialog = ConfirmDialogState {
                is_open: true,
                title: "Review SQL Operation".to_string(),
                message: format!("Target: {target}\n\n{risk}"),
                action: Some(ConfirmAction::ExecuteSql { sql, read_only }),
            };
        } else {
            self.submit_sql_execution(sql, read_only);
        }
    }

    fn submit_sql_execution(&mut self, sql: String, read_only: bool) {
        let query_id = self.next_sql_query_id;
        self.next_sql_query_id = self.next_sql_query_id.wrapping_add(1).max(1);
        self.active_sql_query_id = Some(query_id);
        self.sql_query_running = true;
        self.last_query_result = None;
        self.db_worker.send(DbRequest::ExecuteSql {
            query_id,
            sql,
            read_only,
        });
    }

    fn queue_ddl_execution(&mut self, sql: String, operation: &str) {
        let target = self
            .active_connection
            .as_ref()
            .map(|connection| {
                format!(
                    "{} — {} / {}",
                    connection.name, self.host_port, self.current_db
                )
            })
            .unwrap_or_else(|| format!("{} / {}", self.host_port, self.current_db));
        self.confirm_dialog = ConfirmDialogState {
            is_open: true,
            title: "Review Generated SQL".to_string(),
            message: format!("{operation}\nTarget: {target}"),
            action: Some(ConfirmAction::ExecuteDdl(sql)),
        };
    }

    fn has_open_transaction(&self) -> bool {
        self.transaction_open
            || self
                .connected_servers
                .iter()
                .any(|server| server.transaction_open)
    }

    fn request_database_switch(&mut self, db_name: String) {
        if self.transaction_open {
            self.confirm_dialog = ConfirmDialogState {
                is_open: true,
                title: "Switch database with open transaction".to_string(),
                message: format!(
                    "Switching database closes the current PostgreSQL session and rolls back uncommitted changes. Switch to '{db_name}' anyway?"
                ),
                action: Some(ConfirmAction::SwitchDatabaseWithOpenTransaction { db_name }),
            };
        } else {
            self.db_worker.send(DbRequest::SwitchDatabase(db_name));
        }
    }

    fn request_activity_refresh(&mut self) {
        self.db_worker.send(DbRequest::FetchActivity);
        self.activity_last_requested = Some(Instant::now());
    }

    fn request_system_stats_refresh(&mut self) {
        self.db_worker.send(DbRequest::FetchSystemStats);
    }

    fn connected_connection_ids(&self) -> HashSet<String> {
        let mut ids = self
            .connected_servers
            .iter()
            .map(|server| server.config.id.clone())
            .collect::<HashSet<_>>();
        if self.is_connected {
            if let Some(connection) = &self.active_connection {
                ids.insert(connection.id.clone());
            }
        }
        ids
    }

    fn request_standby_promotion(
        &mut self,
        cluster_id: &str,
        connection_id: &str,
        old_primary_fenced: bool,
    ) {
        if !old_primary_fenced {
            self.show_toast(
                "Promotion cancelled: confirm the old primary is fenced first",
                true,
            );
            return;
        }

        let Some(cluster) = self
            .config
            .ha_clusters
            .iter()
            .find(|cluster| cluster.id == cluster_id)
            .cloned()
        else {
            self.show_toast("Promotion cancelled: HA cluster no longer exists", true);
            return;
        };
        if !cluster.connection_ids.iter().any(|id| id == connection_id) {
            self.show_toast(
                "Promotion cancelled: node is no longer in this cluster",
                true,
            );
            return;
        }

        let nodes = self.ha_nodes();
        let stale_after = Duration::from_secs(self.config.ha_monitoring.stale_after_seconds);
        let target_is_fresh_standby = nodes.iter().any(|node| {
            node.connection_id == connection_id
                && node.is_connected
                && node.error.is_none()
                && !node.is_refreshing
                && node
                    .last_updated
                    .is_some_and(|updated| updated.elapsed() < stale_after)
                && node
                    .status
                    .as_ref()
                    .is_some_and(|status| status.role == NodeRole::Standby)
        });
        if !target_is_fresh_standby {
            self.show_toast(
                "Promotion cancelled: target must be a freshly verified, connected standby",
                true,
            );
            return;
        }

        let another_primary_is_online = cluster.connection_ids.iter().any(|id| {
            id != connection_id
                && nodes.iter().any(|node| {
                    node.connection_id == *id
                        && node.is_connected
                        && node.error.is_none()
                        && node
                            .last_updated
                            .is_some_and(|updated| updated.elapsed() < stale_after)
                        && node
                            .status
                            .as_ref()
                            .is_some_and(|status| status.role == NodeRole::Primary)
                })
        });
        if another_primary_is_online {
            self.show_toast(
                "Promotion cancelled: another reachable primary is still reporting",
                true,
            );
            return;
        }

        if let Some(server) = self
            .connected_servers
            .iter_mut()
            .find(|server| server.config.id == connection_id)
        {
            if server.is_busy || server.transaction_open {
                self.show_toast(
                    "Promotion cancelled: finish the node's current operation or transaction first",
                    true,
                );
                return;
            }
            server.worker.send(DbRequest::PromoteStandby);
        } else if self.is_connected
            && self
                .active_connection
                .as_ref()
                .is_some_and(|connection| connection.id == connection_id)
        {
            if self.is_busy || self.transaction_open {
                self.show_toast(
                    "Promotion cancelled: finish the node's current operation or transaction first",
                    true,
                );
                return;
            }
            self.db_worker.send(DbRequest::PromoteStandby);
        } else {
            self.show_toast("Promotion cancelled: node is no longer connected", true);
            return;
        }

        self.show_toast("Promotion requested from PostgreSQL", false);
    }

    fn request_provisioning_preflight(&mut self, connection_ids: Vec<String>) {
        for connection_id in connection_ids {
            self.ha_provisioning.begin_preflight(connection_id.clone());
            if self.is_connected
                && self
                    .active_connection
                    .as_ref()
                    .is_some_and(|connection| connection.id == connection_id)
            {
                self.db_worker.send(DbRequest::FetchProvisioningPreflight);
            } else if let Some(server) = self
                .connected_servers
                .iter_mut()
                .find(|server| server.config.id == connection_id)
            {
                server.worker.send(DbRequest::FetchProvisioningPreflight);
            } else {
                self.ha_provisioning.finish_preflight(
                    connection_id,
                    Err("The selected saved connection is no longer connected.".to_string()),
                );
            }
        }
    }

    fn request_ha_refresh(&mut self) {
        let mut requested = false;
        if self.is_connected && !self.is_busy && !self.active_ha_status_pending {
            self.db_worker.send(DbRequest::FetchHaStatus);
            self.active_ha_status_pending = true;
            requested = true;
        }
        for server in &mut self.connected_servers {
            if !server.is_busy && !server.ha_status_pending {
                server.worker.send(DbRequest::FetchHaStatus);
                server.ha_status_pending = true;
                requested = true;
            }
        }
        if requested {
            self.ha_last_requested = Some(Instant::now());
        } else if !self.active_ha_status_pending
            && !self
                .connected_servers
                .iter()
                .any(|server| server.ha_status_pending)
        {
            self.ha_last_requested = None;
        }
    }

    fn record_ha_event(&mut self, severity: HaEventSeverity, message: String) {
        if severity != HaEventSeverity::Info {
            self.show_toast(message.clone(), true);
        }
        self.ha_events.push_front(HaStatusChange {
            occurred_at: Instant::now(),
            severity,
            message,
        });
        self.ha_events.truncate(100);
    }

    fn record_node_status_change(
        &mut self,
        node_name: &str,
        previous: Option<&HaNodeStatus>,
        current: &HaNodeStatus,
    ) {
        if let Some(previous) = previous {
            if previous.role != current.role {
                self.record_ha_event(
                    HaEventSeverity::Critical,
                    format!(
                        "{node_name} role changed from {} to {}",
                        previous.role.label(),
                        current.role.label()
                    ),
                );
            }
        } else {
            self.record_ha_event(
                HaEventSeverity::Info,
                format!("{node_name} role detected as {}", current.role.label()),
            );
        }

        if self.config.ha_monitoring.alert_on_lag {
            let threshold = self.config.ha_monitoring.lag_threshold_seconds;
            let current_lag = max_reported_lag(current);
            let previous_lag = previous.and_then(max_reported_lag);
            if current_lag.is_some_and(|lag| lag > threshold)
                && !previous_lag.is_some_and(|lag| lag > threshold)
            {
                self.record_ha_event(
                    HaEventSeverity::Warning,
                    format!(
                        "{node_name} reported replication lag above {:.3}s",
                        threshold
                    ),
                );
            }
        }
    }

    fn ha_nodes(&self) -> Vec<HaNode> {
        self.config
            .saved_connections
            .iter()
            .map(|config| {
                if self
                    .active_connection
                    .as_ref()
                    .is_some_and(|active| active.id == config.id)
                    && self.is_connected
                {
                    return HaNode {
                        connection_id: config.id.clone(),
                        name: config.name.clone(),
                        host_port: self.host_port.clone(),
                        database: self.current_db.clone(),
                        configured_host: config.host.clone(),
                        configured_port: config.port,
                        status: self.active_ha_status.clone(),
                        error: self.active_ha_error.clone(),
                        last_updated: self.active_ha_last_updated,
                        is_refreshing: self.active_ha_status_pending,
                        is_connected: true,
                    };
                }

                if let Some(server) = self
                    .connected_servers
                    .iter()
                    .find(|server| server.config.id == config.id)
                {
                    return HaNode {
                        connection_id: config.id.clone(),
                        name: config.name.clone(),
                        host_port: server.host_port.clone(),
                        database: server.current_db.clone(),
                        configured_host: server.config.host.clone(),
                        configured_port: server.config.port,
                        status: server.ha_status.clone(),
                        error: server.ha_error.clone(),
                        last_updated: server.ha_last_updated,
                        is_refreshing: server.ha_status_pending,
                        is_connected: true,
                    };
                }

                let cached = self
                    .ha_node_cache
                    .get(&config.id)
                    .cloned()
                    .unwrap_or_default();
                HaNode {
                    connection_id: config.id.clone(),
                    name: config.name.clone(),
                    host_port: format!("{}:{}", config.host, config.port),
                    database: config.database.clone(),
                    configured_host: config.host.clone(),
                    configured_port: config.port,
                    status: cached.status,
                    error: cached.error,
                    last_updated: cached.last_updated,
                    is_refreshing: false,
                    is_connected: cached.is_connected,
                }
            })
            .collect()
    }

    fn reset_active_server_view(&mut self) {
        self.databases.clear();
        self.tables.clear();
        self.selected_table = None;
        self.current_table_data = None;
        self.current_columns.clear();
        self.roles.clear();
        self.activity_snapshot = None;
        self.activity_updated_at = None;
        self.activity_last_requested = None;
        self.system_stats_snapshot = None;
        self.system_stats_updated_at = None;
        self.last_query_result = None;
        self.sql_query_running = false;
        self.active_sql_query_id = None;
        self.table_data_state = DataTableState::default();
        self.sidebar.reset_object_tree();
    }

    fn connect_to_server(&mut self, config: crate::models::ConnectionConfig) {
        if self
            .active_connection
            .as_ref()
            .is_some_and(|active| active.id == config.id)
            && self.is_connected
        {
            self.connection_modal.is_open = false;
            self.show_toast("This server is already connected", false);
            return;
        }

        if self
            .connected_servers
            .iter()
            .any(|server| server.config.id == config.id)
        {
            self.switch_active_server(&config.id);
            return;
        }

        if self.is_connected {
            if let Some(active_config) = self.active_connection.take() {
                let old_worker = std::mem::replace(&mut self.db_worker, DbWorker::new());
                self.connected_servers.push(ConnectedServer {
                    config: active_config,
                    worker: old_worker,
                    current_db: self.current_db.clone(),
                    host_port: self.host_port.clone(),
                    is_busy: self.is_busy,
                    transaction_open: self.transaction_open,
                    ha_status: self.active_ha_status.take(),
                    ha_error: self.active_ha_error.take(),
                    ha_status_pending: self.active_ha_status_pending,
                    ha_last_updated: self.active_ha_last_updated,
                });
            }
        }

        self.is_connected = false;
        self.is_busy = false;
        self.sql_query_running = false;
        self.transaction_open = false;
        self.active_connection = None;
        self.active_ha_status = None;
        self.active_ha_error = None;
        self.active_ha_status_pending = false;
        self.active_ha_last_updated = None;
        self.pending_connection = Some(config.clone());
        self.current_db.clear();
        self.host_port.clear();
        self.reset_active_server_view();
        self.connection_modal.current_cfg = config.clone();
        self.connection_modal.error_message = None;
        self.db_worker.send(DbRequest::Connect(config));
    }

    fn switch_active_server(&mut self, connection_id: &str) {
        let Some(server_index) = self
            .connected_servers
            .iter()
            .position(|server| server.config.id == connection_id)
        else {
            return;
        };

        let server = self.connected_servers.remove(server_index);
        let old_worker = std::mem::replace(&mut self.db_worker, server.worker);
        if self.is_connected {
            if let Some(active_config) = self.active_connection.take() {
                self.connected_servers.push(ConnectedServer {
                    config: active_config,
                    worker: old_worker,
                    current_db: self.current_db.clone(),
                    host_port: self.host_port.clone(),
                    is_busy: self.is_busy,
                    transaction_open: self.transaction_open,
                    ha_status: self.active_ha_status.take(),
                    ha_error: self.active_ha_error.take(),
                    ha_status_pending: self.active_ha_status_pending,
                    ha_last_updated: self.active_ha_last_updated,
                });
            }
        }

        self.active_connection = Some(server.config);
        self.current_db = server.current_db;
        self.host_port = server.host_port;
        self.is_connected = true;
        self.is_busy = server.is_busy;
        self.transaction_open = server.transaction_open;
        self.sql_query_running = false;
        self.active_ha_status = server.ha_status;
        self.active_ha_error = server.ha_error;
        self.active_ha_status_pending = server.ha_status_pending;
        self.active_ha_last_updated = server.ha_last_updated;
        self.ha_last_requested = None;
        self.pending_connection = None;
        self.connection_modal.is_open = false;
        self.reset_active_server_view();
        if self.active_tab == ActiveTab::Roles {
            self.db_worker.send(DbRequest::FetchRoles);
        }
        if self.active_tab == ActiveTab::Activity {
            self.request_activity_refresh();
        }
        if self.active_tab == ActiveTab::SystemStats {
            self.request_system_stats_refresh();
        }
        self.db_worker.send(DbRequest::FetchDatabases);
    }

    fn poll_inactive_server_responses(&mut self) {
        let mut errors = Vec::new();
        let mut disconnected_server_ids = Vec::new();
        let mut status_changes = Vec::new();
        let mut new_events = Vec::new();
        for server in &mut self.connected_servers {
            while let Some(response) = server.worker.try_recv() {
                match response {
                    DbResponse::Busy(is_busy) => server.is_busy = is_busy,
                    DbResponse::TransactionState(is_open) => server.transaction_open = is_open,
                    DbResponse::QueryCancelled { .. } => {}
                    DbResponse::QueryResult(Ok(_)) => {}
                    DbResponse::Disconnected => {
                        disconnected_server_ids.push(server.config.id.clone());
                        self.ha_provisioning.finish_preflight(
                            server.config.id.clone(),
                            Err("The connection was lost during preflight.".to_string()),
                        );
                        if let Some(snapshot) = self.ha_node_cache.get_mut(&server.config.id) {
                            snapshot.is_connected = false;
                        }
                        new_events.push((
                            HaEventSeverity::Warning,
                            format!("{} disconnected", server.config.name),
                        ));
                    }
                    DbResponse::ConnectionFailed(error) | DbResponse::OperationFailed(error) => {
                        errors.push(format!("{}: {}", server.config.name, error));
                    }
                    DbResponse::ProvisioningPreflightFetched {
                        connection_id,
                        result,
                    } => self.ha_provisioning.finish_preflight(connection_id, result),
                    DbResponse::StandbyPromoted(result) => match result {
                        Ok(true) => new_events.push((
                            HaEventSeverity::Info,
                            format!("{} was promoted to primary", server.config.name),
                        )),
                        Ok(false) => errors.push(format!(
                            "{}: PostgreSQL did not confirm promotion",
                            server.config.name
                        )),
                        Err(error) => errors.push(format!("{}: {error}", server.config.name)),
                    },
                    DbResponse::HaStatusFetched(result) => {
                        server.ha_status_pending = false;
                        match result {
                            Ok(status) => {
                                server.ha_last_updated = Some(Instant::now());
                                if server.ha_error.is_some() {
                                    new_events.push((
                                        HaEventSeverity::Info,
                                        format!(
                                            "{} HA status checks recovered",
                                            server.config.name
                                        ),
                                    ));
                                }
                                status_changes.push((
                                    server.config.name.clone(),
                                    server.ha_status.clone(),
                                    status.clone(),
                                ));
                                self.ha_node_cache.insert(
                                    server.config.id.clone(),
                                    HaNodeSnapshot {
                                        status: Some(status.clone()),
                                        error: None,
                                        last_updated: server.ha_last_updated,
                                        is_connected: true,
                                    },
                                );
                                server.ha_status = Some(status);
                                server.ha_error = None;
                            }
                            Err(error) => {
                                if server.ha_error.is_none()
                                    && self.config.ha_monitoring.alert_on_status_check_failure
                                {
                                    new_events.push((
                                        HaEventSeverity::Warning,
                                        format!(
                                            "{} HA status check failed: {error}",
                                            server.config.name
                                        ),
                                    ));
                                }
                                self.ha_node_cache.insert(
                                    server.config.id.clone(),
                                    HaNodeSnapshot {
                                        status: server.ha_status.clone(),
                                        error: Some(error.clone()),
                                        last_updated: server.ha_last_updated,
                                        is_connected: true,
                                    },
                                );
                                server.ha_error = Some(error.clone());
                                errors.push(format!("{}: {}", server.config.name, error));
                            }
                        }
                    }
                    DbResponse::QueryResult(Err(error))
                    | DbResponse::TableDataResult(Err(error))
                    | DbResponse::DatabasesFetched(Err(error))
                    | DbResponse::RolesFetched(Err(error))
                    | DbResponse::ActivityFetched(Err(error))
                    | DbResponse::SystemStatsFetched(Err(error))
                    | DbResponse::SchemasFetched {
                        result: Err(error), ..
                    }
                    | DbResponse::ObjectsFetched {
                        result: Err(error), ..
                    }
                    | DbResponse::ColumnsFetched(Err(error)) => {
                        errors.push(format!("{}: {}", server.config.name, error));
                    }
                    _ => {}
                }
            }
        }

        if !disconnected_server_ids.is_empty() {
            self.connected_servers
                .retain(|server| !disconnected_server_ids.contains(&server.config.id));
        }

        for error in errors {
            self.show_toast(error, true);
        }
        for (node_name, previous, current) in status_changes {
            self.record_node_status_change(&node_name, previous.as_ref(), &current);
        }
        for (severity, message) in new_events {
            self.record_ha_event(severity, message);
        }
    }

    fn poll_db_responses(&mut self, ctx: &egui::Context) {
        self.poll_inactive_server_responses();
        while let Some(resp) = self.db_worker.try_recv() {
            match resp {
                DbResponse::Connected {
                    server_version: _,
                    current_db,
                    host_port,
                } => {
                    self.is_connected = true;
                    self.transaction_open = false;
                    self.active_connection = self.pending_connection.take();
                    self.current_db = current_db.clone();
                    self.host_port = host_port.clone();
                    self.connection_modal.is_open = false;
                    self.show_toast(
                        format!("Connected to {} on {}", current_db, host_port),
                        false,
                    );
                    if let Some(connection) = &self.active_connection {
                        let snapshot = self.ha_node_cache.entry(connection.id.clone()).or_default();
                        snapshot.is_connected = true;
                        snapshot.error = None;
                    }
                    self.sidebar.reset_object_tree();
                    self.db_worker.send(DbRequest::FetchDatabases);
                    if self.active_tab == ActiveTab::Roles {
                        self.db_worker.send(DbRequest::FetchRoles);
                    }
                    if self.active_tab == ActiveTab::Activity {
                        self.request_activity_refresh();
                    }
                    if self.active_tab == ActiveTab::SystemStats {
                        self.request_system_stats_refresh();
                    }
                    let cached = self
                        .active_connection
                        .as_ref()
                        .and_then(|connection| self.ha_node_cache.get(&connection.id))
                        .cloned()
                        .unwrap_or_default();
                    self.active_ha_status = cached.status;
                    self.active_ha_error = None;
                    self.active_ha_status_pending = false;
                    self.active_ha_last_updated = cached.last_updated;
                    self.ha_last_requested = None;
                    self.request_ha_refresh();
                }
                DbResponse::ConnectionFailed(err) => {
                    if let Some(connection) = self.pending_connection.take() {
                        let snapshot = self.ha_node_cache.entry(connection.id).or_default();
                        snapshot.is_connected = false;
                        snapshot.error = Some(err.clone());
                        if self.config.ha_monitoring.alert_on_status_check_failure {
                            self.record_ha_event(
                                HaEventSeverity::Warning,
                                format!("{} connection failed: {err}", connection.name),
                            );
                        }
                    }
                    self.is_connected = false;
                    self.active_connection = None;
                    self.active_ha_status = None;
                    self.active_ha_error = None;
                    self.active_ha_status_pending = false;
                    self.active_ha_last_updated = None;
                    self.connection_modal.error_message = Some(err.clone());
                    self.show_toast(format!("Connection error: {}", err), true);
                }
                DbResponse::Disconnected => {
                    if let Some(connection) = &self.active_connection {
                        self.ha_provisioning.finish_preflight(
                            connection.id.clone(),
                            Err("The connection was lost during preflight.".to_string()),
                        );
                    }
                    if let Some(connection) = &self.active_connection {
                        if let Some(snapshot) = self.ha_node_cache.get_mut(&connection.id) {
                            snapshot.is_connected = false;
                        }
                    }
                    if let Some(connection) = &self.active_connection {
                        self.record_ha_event(
                            HaEventSeverity::Warning,
                            format!("{} disconnected", connection.name),
                        );
                    }
                    self.is_connected = false;
                    self.transaction_open = false;
                    self.sql_query_running = false;
                    self.active_connection = None;
                    self.is_busy = false;
                    self.active_ha_status = None;
                    self.active_ha_error = None;
                    self.active_ha_status_pending = false;
                    self.active_ha_last_updated = None;
                    self.reset_active_server_view();
                    self.show_toast("Disconnected from active PostgreSQL server", false);
                }
                DbResponse::DatabasesFetched(res) => match res {
                    Ok(dbs) => {
                        self.databases = dbs;
                    }
                    Err(e) => {
                        self.show_toast(format!("Error fetching databases: {}", e), true);
                    }
                },
                DbResponse::RolesFetched(result) => match result {
                    Ok(roles) => self.roles = roles,
                    Err(error) => self.show_toast(error, true),
                },
                DbResponse::ActivityFetched(result) => match result {
                    Ok(snapshot) => {
                        self.activity_snapshot = Some(snapshot);
                        self.activity_updated_at = Some(Instant::now());
                    }
                    Err(error) => self.show_toast(error, true),
                },
                DbResponse::SystemStatsFetched(result) => match result {
                    Ok(snapshot) => {
                        self.system_stats_snapshot = Some(snapshot);
                        self.system_stats_updated_at = Some(Instant::now());
                    }
                    Err(error) => self.show_toast(error, true),
                },
                DbResponse::ProvisioningPreflightFetched {
                    connection_id,
                    result,
                } => {
                    self.ha_provisioning.finish_preflight(connection_id, result);
                }
                DbResponse::StandbyPromoted(result) => match result {
                    Ok(true) => self.show_toast("Standby promoted to primary", false),
                    Ok(false) => self.show_toast("PostgreSQL did not confirm promotion", true),
                    Err(error) => self.show_toast(error, true),
                },
                DbResponse::SchemasFetched { database, result } => {
                    if database == self.current_db {
                        if let Err(error) = &result {
                            self.show_toast(format!("Error fetching schemas: {}", error), true);
                        }
                        self.sidebar.receive_schemas(result);
                    }
                }
                DbResponse::ObjectsFetched {
                    database,
                    key,
                    result,
                } => {
                    if database == self.current_db {
                        if let Err(error) = &result {
                            self.show_toast(format!("Error fetching objects: {}", error), true);
                        }
                        if let Ok(objects) = &result {
                            if let Some(schema) = key.schema.as_deref() {
                                let table_type = match key.kind {
                                    DbObjectKind::Table => Some("BASE TABLE"),
                                    DbObjectKind::View => Some("VIEW"),
                                    DbObjectKind::MaterializedView => Some("MATERIALIZED VIEW"),
                                    _ => None,
                                };
                                if let Some(table_type) = table_type {
                                    self.tables.retain(|table| {
                                        table.schema != schema || table.table_type != table_type
                                    });
                                    self.tables.extend(objects.iter().map(|object| TableItem {
                                        schema: schema.to_string(),
                                        name: object.name.clone(),
                                        table_type: table_type.to_string(),
                                    }));
                                }
                            }
                        }
                        self.sidebar.receive_objects(&key, result);
                    }
                }
                DbResponse::DatabaseSwitched {
                    db_name,
                    server_version: _,
                } => {
                    self.current_db = db_name.clone();
                    self.transaction_open = false;
                    self.system_stats_snapshot = None;
                    self.system_stats_updated_at = None;
                    if let Some(connection) = &mut self.active_connection {
                        connection.database = db_name.clone();
                    }
                    self.selected_table = None;
                    self.current_table_data = None;
                    self.current_columns.clear();
                    self.table_data_state.editing_row = None;
                    self.table_data_state.adding_row = None;
                    self.table_data_state.mutation_pending = false;
                    self.tables.clear();
                    self.sidebar.reset_object_tree();
                    self.show_toast(format!("Switched to database '{}'", db_name), false);
                    // Object catalogs are fetched when their tree nodes are expanded.
                    self.db_worker.send(DbRequest::FetchDatabases);
                    if self.active_tab == ActiveTab::SystemStats {
                        self.request_system_stats_refresh();
                    }
                }
                DbResponse::TablesFetched(res) => match res {
                    Ok(tables) => {
                        self.tables = tables;
                    }
                    Err(e) => {
                        self.show_toast(format!("Error fetching tables: {}", e), true);
                    }
                },
                DbResponse::HaStatusFetched(result) => {
                    self.active_ha_status_pending = false;
                    match result {
                        Ok(status) => {
                            self.active_ha_last_updated = Some(Instant::now());
                            if self.active_ha_error.is_some() {
                                let name = self
                                    .active_connection
                                    .as_ref()
                                    .map(|connection| connection.name.as_str())
                                    .unwrap_or("Active server");
                                self.record_ha_event(
                                    HaEventSeverity::Info,
                                    format!("{name} HA status checks recovered"),
                                );
                            }
                            let name = self
                                .active_connection
                                .as_ref()
                                .map(|connection| connection.name.clone())
                                .unwrap_or_else(|| "Active server".to_string());
                            let previous_status = self.active_ha_status.clone();
                            self.record_node_status_change(
                                &name,
                                previous_status.as_ref(),
                                &status,
                            );
                            self.active_ha_status = Some(status);
                            self.active_ha_error = None;
                            if let Some(connection) = &self.active_connection {
                                self.ha_node_cache.insert(
                                    connection.id.clone(),
                                    HaNodeSnapshot {
                                        status: self.active_ha_status.clone(),
                                        error: None,
                                        last_updated: self.active_ha_last_updated,
                                        is_connected: true,
                                    },
                                );
                            }
                        }
                        Err(error) => {
                            if self.active_ha_error.is_none()
                                && self.config.ha_monitoring.alert_on_status_check_failure
                            {
                                let name = self
                                    .active_connection
                                    .as_ref()
                                    .map(|connection| connection.name.as_str())
                                    .unwrap_or("Active server");
                                self.record_ha_event(
                                    HaEventSeverity::Warning,
                                    format!("{name} HA status check failed: {error}"),
                                );
                            }
                            self.active_ha_error = Some(error.clone());
                            if let Some(connection) = &self.active_connection {
                                self.ha_node_cache.insert(
                                    connection.id.clone(),
                                    HaNodeSnapshot {
                                        status: self.active_ha_status.clone(),
                                        error: Some(error.clone()),
                                        last_updated: self.active_ha_last_updated,
                                        is_connected: true,
                                    },
                                );
                            }
                            self.show_toast(error, true);
                        }
                    }
                }
                DbResponse::TableDataResult(res) => match res {
                    Ok(data) => {
                        self.current_table_data = Some(data);
                        self.active_tab = ActiveTab::TableView;
                    }
                    Err(e) => {
                        self.show_toast(format!("Error fetching data: {}", e), true);
                    }
                },
                DbResponse::ColumnsFetched(res) => match res {
                    Ok((schema, table, columns)) => {
                        self.selected_table = Some((schema, table));
                        self.current_columns = columns;
                    }
                    Err(e) => {
                        self.show_toast(format!("Error fetching schema: {}", e), true);
                    }
                },
                DbResponse::QueryResult(res) => {
                    let has_more = res.as_ref().is_ok_and(|result| result.has_more_rows);
                    self.sql_query_running = false;
                    if !has_more {
                        self.active_sql_query_id = None;
                    }
                    self.last_query_result = Some(res);
                    self.active_tab = ActiveTab::SqlEditor;
                }
                DbResponse::QueryCancelled { query_id } => {
                    if self.active_sql_query_id != Some(query_id) {
                        continue;
                    }
                    self.sql_query_running = false;
                    self.active_sql_query_id = None;
                    if let Some(Ok(result)) = &mut self.last_query_result {
                        result.has_more_rows = false;
                    }
                    self.show_toast(
                        "Cancellation requested; PostgreSQL may have completed the statement before the request arrived. Rows already fetched are retained.",
                        false,
                    );
                }
                DbResponse::TransactionState(is_open) => {
                    self.transaction_open = is_open;
                }
                DbResponse::BackupRestorePreflight(result) => {
                    self.backup_restore_dialog.set_preflight(result);
                }
                DbResponse::BackupRestoreProgress(line) => {
                    self.backup_restore_dialog.add_progress(line);
                }
                DbResponse::BackupRestoreFinished {
                    database,
                    is_restore,
                    result,
                } => {
                    match &result {
                        Ok(message) => self.show_toast(message.clone(), false),
                        Err(error) => self.show_toast(error.clone(), true),
                    }
                    self.backup_restore_dialog.finish(result);
                    if is_restore && self.current_db == database {
                        self.tables.clear();
                        self.sidebar.reset_object_tree();
                        self.db_worker.send(DbRequest::FetchDatabases);
                    }
                }
                DbResponse::OperationSuccess {
                    message,
                    refresh_tables,
                    refresh_columns,
                } => {
                    self.show_toast(message, false);
                    if refresh_tables {
                        self.tables.clear();
                        self.sidebar.reset_object_tree();
                        self.db_worker.send(DbRequest::FetchDatabases);
                    }
                    if refresh_columns {
                        self.table_data_state.editing_row = None;
                        self.table_data_state.adding_row = None;
                        self.table_data_state.mutation_pending = false;
                        if let Some((ref s, ref t)) = self.selected_table {
                            self.db_worker.send(DbRequest::FetchColumns {
                                schema: s.clone(),
                                table: t.clone(),
                            });
                            // Also refresh table data if open
                            let offset = self.table_data_state.current_page
                                * self.table_data_state.page_limit;
                            self.db_worker.send(DbRequest::FetchTableData {
                                schema: s.clone(),
                                table: t.clone(),
                                limit: self.table_data_state.page_limit,
                                offset,
                            });
                        }
                    }
                }
                DbResponse::OperationFailed(err) => {
                    self.table_data_state.mutation_pending = false;
                    self.show_toast(err, true);
                }
                DbResponse::InsertRowFailed {
                    schema,
                    table,
                    details,
                } => {
                    self.table_data_state.mutation_pending = false;
                    self.insert_error_details = Some(details);
                    self.show_insert_error_details = false;
                    self.show_toast(
                        format!(
                            "Could not insert a row into {schema}.{table}. Check required fields, data types, constraints, or permissions. Use “View insert error” for PostgreSQL details."
                        ),
                        true,
                    );
                }
                DbResponse::Busy(busy) => {
                    self.is_busy = busy;
                }
            }
            ctx.request_repaint();
        }
    }
}

fn quote_sql_ident(value: &str) -> String {
    format!("\"{}\"", value.replace('"', "\"\""))
}

fn delete_row_preview_sql(
    schema: &str,
    table: &str,
    primary_key: &[(String, CellValue)],
) -> String {
    let predicate = primary_key
        .iter()
        .map(|(name, value)| {
            let column = quote_sql_ident(name);
            if value.is_null {
                format!("{column} IS NULL")
            } else {
                let escaped = value.text.replace('\\', "\\\\").replace('\'', "\\'");
                format!("{column} IS NOT DISTINCT FROM E'{escaped}'")
            }
        })
        .collect::<Vec<_>>()
        .join(" AND ");
    format!(
        "DELETE FROM {}.{} WHERE {predicate};",
        quote_sql_ident(schema),
        quote_sql_ident(table)
    )
}

fn max_reported_lag(status: &HaNodeStatus) -> Option<f64> {
    match &status.replication {
        ReplicationStatus::Primary { standbys } => standbys
            .iter()
            .flat_map(|standby| {
                [
                    standby.write_lag_seconds,
                    standby.flush_lag_seconds,
                    standby.replay_lag_seconds,
                ]
            })
            .flatten()
            .reduce(f64::max),
        ReplicationStatus::Standby { .. } | ReplicationStatus::Unknown { .. } => None,
    }
}

impl eframe::App for PgMiniApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_update_check(ctx);
        self.poll_db_responses(ctx);
        if !self.allow_close_after_transaction_warning
            && ctx.input(|input| input.viewport().close_requested())
        {
            if self.backup_restore_dialog.is_running() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.close_backup_restore_warning = true;
            } else if self.has_open_transaction() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.close_transaction_warning = true;
            }
        }
        if self.active_tab == ActiveTab::Activity {
            ctx.request_repaint_after(Duration::from_secs(1));
            if self.is_connected
                && !self.is_busy
                && self
                    .activity_last_requested
                    .is_none_or(|last| last.elapsed() >= Duration::from_secs(15))
            {
                self.request_activity_refresh();
            }
        }
        if self.is_connected || !self.connected_servers.is_empty() {
            ctx.request_repaint_after(Duration::from_secs(1));
            if self.ha_last_requested.is_none_or(|last| {
                last.elapsed()
                    >= Duration::from_secs(
                        self.config
                            .ha_monitoring
                            .refresh_interval_seconds
                            .clamp(5, 300),
                    )
            }) {
                self.request_ha_refresh();
            }
        }

        // Top Navigation Bar
        let mut switch_to_server = None;
        let active_server_id = self
            .active_connection
            .as_ref()
            .map(|config| config.id.clone());
        let connected_ids = self.connected_connection_ids();
        let mut server_options: Vec<(String, String)> = self
            .config
            .saved_connections
            .iter()
            .map(|config| {
                let server = self
                    .connected_servers
                    .iter()
                    .find(|server| server.config.id == config.id);
                let endpoint = server
                    .map(|server| format!("{} / {}", server.host_port, server.current_db))
                    .or_else(|| {
                        self.active_connection
                            .as_ref()
                            .filter(|active| self.is_connected && active.id == config.id)
                            .map(|_| format!("{} / {}", self.host_port, self.current_db))
                    })
                    .unwrap_or_else(|| {
                        format!("{}:{} / {}", config.host, config.port, config.database)
                    });
                let connection_state = if connected_ids.contains(&config.id) {
                    "Connected"
                } else {
                    "Saved"
                };
                (
                    config.id.clone(),
                    format!("{} — {} ({connection_state})", config.name, endpoint),
                )
            })
            .collect();
        if self.is_connected
            && let Some(config) = &self.active_connection
            && !server_options.iter().any(|(id, _)| id == &config.id)
        {
            server_options.push((
                config.id.clone(),
                format!(
                    "{} — {} / {} (Connected)",
                    config.name, self.host_port, self.current_db
                ),
            ));
        }

        TopBottomPanel::top("top_panel").show(ctx, |ui| {
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("⚡ pg-mini")
                        .strong()
                        .size(18.0)
                        .color(Color32::from_rgb(80, 180, 255)),
                );
                ui.label(
                    RichText::new("Lightweight PostgreSQL Manager")
                        .size(11.0)
                        .color(Color32::GRAY),
                );

                ui.separator();

                if server_options.len() > 1 {
                    let active_label = active_server_id
                        .as_ref()
                        .and_then(|id| server_options.iter().find(|(server_id, _)| server_id == id))
                        .map(|(_, label)| label.as_str())
                        .unwrap_or("Select server");
                    egui::ComboBox::from_id_salt("active_postgres_server")
                        .selected_text(active_label)
                        .width(230.0)
                        .show_ui(ui, |ui| {
                            for (server_id, label) in &server_options {
                                if ui
                                    .add_enabled(
                                        !self.is_busy && !self.backup_restore_dialog.is_open(),
                                        egui::SelectableLabel::new(
                                            active_server_id.as_ref() == Some(server_id),
                                            label,
                                        ),
                                    )
                                    .clicked()
                                {
                                    if active_server_id.as_ref() != Some(server_id) {
                                        switch_to_server = Some(server_id.clone());
                                    }
                                }
                            }
                        });
                }

                if self.is_connected {
                    ui.label(RichText::new("●").color(Color32::from_rgb(50, 220, 80)));
                    ui.label(
                        RichText::new(format!("{}/{}", self.host_port, self.current_db)).strong(),
                    );
                    if ui
                        .add_enabled(
                            !self.is_busy && !self.backup_restore_dialog.is_open(),
                            egui::Button::new("🔌 Disconnect"),
                        )
                        .clicked()
                    {
                        if self.transaction_open {
                            self.confirm_dialog = ConfirmDialogState {
                                is_open: true,
                                title: "Disconnect with open transaction".to_string(),
                                message: "Disconnecting closes this PostgreSQL session and rolls back any uncommitted changes. Commit or roll back explicitly first, or confirm to disconnect.".to_string(),
                                action: Some(ConfirmAction::DisconnectWithOpenTransaction),
                            };
                        } else {
                            self.db_worker.send(DbRequest::Disconnect);
                        }
                    }
                } else {
                    ui.label(RichText::new("●").color(Color32::from_rgb(220, 50, 50)));
                    ui.label(
                        RichText::new(if self.connected_servers.is_empty() {
                            "Disconnected".to_string()
                        } else {
                            format!("{} other server(s) connected", self.connected_servers.len())
                        })
                        .color(Color32::GRAY),
                    );
                }

                if ui
                    .add_enabled(
                        !self.is_busy && !self.backup_restore_dialog.is_open(),
                        egui::Button::new(
                            RichText::new("➕ Connect Server")
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(Color32::from_rgb(16, 145, 90))
                        .rounding(egui::Rounding::same(6.0)),
                    )
                    .clicked()
                {
                    self.connection_modal.is_open = true;
                }

                if self.is_busy {
                    ui.label(RichText::new("⏳ Working...").color(Color32::YELLOW));
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("ℹ About").clicked() {
                        self.show_about = true;
                    }

                    // Theme toggle
                    let theme_icon = if self.config.dark_mode {
                        "☀ Light"
                    } else {
                        "🌙 Dark"
                    };
                    if ui.button(theme_icon).clicked() {
                        self.config.dark_mode = !self.config.dark_mode;
                        setup_custom_theme(ctx, self.config.dark_mode);
                        if let Err(error) = ConfigManager::save(&self.config) {
                            self.show_toast(&error, true);
                        }
                    }
                });
            });
            ui.add_space(3.0);
        });
        if let Some(server_id) = switch_to_server {
            if self
                .connected_servers
                .iter()
                .any(|server| server.config.id == server_id)
            {
                self.switch_active_server(&server_id);
            } else if let Some(config) = self
                .config
                .saved_connections
                .iter()
                .find(|config| config.id == server_id)
                .cloned()
            {
                self.connect_to_server(config);
            }
        }

        let mut open_insert_error_details = false;
        // Bottom Status Bar
        TopBottomPanel::bottom("bottom_panel").show(ctx, |ui| {
            ui.horizontal(|ui| {
                if let Some(toast) = &self.toast {
                    if toast.created_at.elapsed() < Duration::from_secs(5) {
                        let color = if toast.is_error {
                            Color32::LIGHT_RED
                        } else {
                            Color32::from_rgb(100, 230, 120)
                        };
                        ui.label(RichText::new(&toast.message).color(color).strong());
                    }
                } else {
                    let status_txt = if self.is_connected {
                        format!(
                            "Connected: {} | Active DB: {}",
                            self.host_port, self.current_db
                        )
                    } else {
                        "Ready | Click 'Connect...' to start".to_string()
                    };
                    ui.label(
                        RichText::new(status_txt)
                            .size(11.0)
                            .color(Color32::DARK_GRAY),
                    );

                    // Update indicator
                    if let Some(update_info) = &self.config.update_info {
                        if update_info.has_update {
                            ui.add_space(16.0);
                            if ui
                                .link(RichText::new("🔔 Update available!").color(Color32::from_rgb(220, 180, 50)).strong())
                                .on_hover_text("Click to view release notes")
                                .clicked()
                            {
                                let _ = open::that(&update_info.release_url);
                            }
                        }
                    }
                }
                if self.insert_error_details.is_some() && ui.button("View insert error").clicked() {
                    open_insert_error_details = true;
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        RichText::new(concat!("v", env!("CARGO_PKG_VERSION")))
                            .size(11.0)
                            .color(Color32::DARK_GRAY),
                    );
                });
            });
            if open_insert_error_details {
                self.show_insert_error_details = true;
            }
        });

        // Left Sidebar: lazy PostgreSQL object browser
        SidePanel::left("left_sidebar")
            .resizable(true)
            .default_width(260.0)
            .width_range(180.0..=450.0)
            .show(ctx, |ui| {
                if let Some(action) = self.sidebar.show_object_browser(
                    ui,
                    &self.databases,
                    &self.current_db,
                    &self.host_port,
                    self.is_connected,
                    self.is_busy,
                ) {
                    match action {
                        SidebarAction::SwitchDatabase(db_name) => {
                            self.request_database_switch(db_name);
                        }
                        SidebarAction::RefreshDatabases => {
                            self.db_worker.send(DbRequest::FetchDatabases);
                        }
                        SidebarAction::SelectTable { schema, table, limit } => {
                            self.selected_table = Some((schema.clone(), table.clone()));
                            self.current_columns.clear();
                            self.table_data_state.editing_row = None;
                            self.table_data_state.adding_row = None;
                            self.table_data_state.page_limit = limit;
                            self.table_data_state.current_page = 0;
                            self.db_worker.send(DbRequest::FetchTableData {
                                schema: schema.clone(),
                                table: table.clone(),
                                limit,
                                offset: 0,
                            });
                            self.db_worker.send(DbRequest::FetchColumns { schema, table });
                        }
                        SidebarAction::CountRows { schema, table } => {
                            let object = DbObjectRef {
                                kind: DbObjectKind::Table,
                                schema: Some(schema),
                                name: table,
                                identity_arguments: None,
                            };
                            self.queue_sql_execution(
                                format!(
                                    "SELECT count(*) AS total_rows FROM {};",
                                    object.qualified_name()
                                ),
                                false,
                            );
                            self.active_tab = ActiveTab::SqlEditor;
                        }
                        SidebarAction::ViewColumns { schema, table } => {
                            self.selected_table = Some((schema.clone(), table.clone()));
                            self.active_tab = ActiveTab::SchemaView;
                            self.db_worker.send(DbRequest::FetchColumns { schema, table });
                        }
                        SidebarAction::OpenInEditor { schema, table } => {
                            self.sql_editor.sql_text = format!("SELECT * FROM \"{}\".\"{}\" LIMIT 100;", schema, table);
                            self.active_tab = ActiveTab::SqlEditor;
                        }
                        SidebarAction::OpenQueryToolForDb(db_name) => {
                            if db_name != self.current_db {
                                self.request_database_switch(db_name);
                            }
                            self.active_tab = ActiveTab::SqlEditor;
                        }
                        SidebarAction::OpenAddColumn { schema, table } => {
                            self.add_column_modal.open_for(&schema, &table);
                        }
                        SidebarAction::OpenCreateTable { schema } => {
                            self.create_table_modal.open_for(&schema);
                        }
                        SidebarAction::OpenDdlForm(form) => {
                            if form.kind == crate::sql_ddl::DdlFormKind::Grant {
                                self.db_worker.send(DbRequest::FetchRoles);
                            }
                            self.object_ddl_modal.open(form);
                        }
                        SidebarAction::ConfirmDropTable { schema, table } => {
                            let sql = format!(
                                "DROP TABLE IF EXISTS {}.{} CASCADE;",
                                quote_sql_ident(&schema),
                                quote_sql_ident(&table)
                            );
                            self.confirm_dialog = ConfirmDialogState {
                                is_open: true,
                                title: "Drop Table".to_string(),
                                message: format!("Permanently drop table '{}.{}' and delete all its data?\n\nSQL preview:\n{sql}", schema, table),
                                action: Some(ConfirmAction::DropTable { schema, table }),
                            };
                        }
                        SidebarAction::ConfirmTruncateTable { schema, table } => {
                            let sql = format!(
                                "TRUNCATE TABLE {}.{} RESTART IDENTITY CASCADE;",
                                quote_sql_ident(&schema),
                                quote_sql_ident(&table)
                            );
                            self.confirm_dialog = ConfirmDialogState {
                                is_open: true,
                                title: "Truncate Table".to_string(),
                                message: format!("Truncate table '{}.{}'? All records will be removed.\n\nSQL preview:\n{sql}", schema, table),
                                action: Some(ConfirmAction::TruncateTable { schema, table }),
                            };
                        }
                        SidebarAction::ConfirmDropDatabase { db_name } => {
                            let sql = format!(
                                "DROP DATABASE IF EXISTS {};",
                                quote_sql_ident(&db_name)
                            );
                            self.confirm_dialog = ConfirmDialogState {
                                is_open: true,
                                title: "Drop Database".to_string(),
                                message: format!("Permanently delete database '{}'?\n\nSQL preview:\n{sql}", db_name),
                                action: Some(ConfirmAction::DropDatabase { db_name }),
                            };
                        }
                        SidebarAction::BackupDatabase { db_name } => {
                            if let Some(file_path) = rfd::FileDialog::new()
                                .add_filter("PostgreSQL custom backup", &["dump"])
                                .set_file_name(format!("{db_name}.dump"))
                                .save_file()
                            {
                                let server = self
                                    .active_connection
                                    .as_ref()
                                    .map(|connection| {
                                        format!(
                                            "{} ({}:{})",
                                            connection.name, connection.host, connection.port
                                        )
                                    })
                                    .unwrap_or_else(|| self.host_port.clone());
                                self.backup_restore_dialog
                                    .begin_backup(db_name.clone(), server, file_path.clone());
                                self.db_worker.send(DbRequest::PreflightBackup {
                                    db_name,
                                    file_path,
                                });
                            }
                        }
                        SidebarAction::RestoreDatabase { db_name } => {
                            if let Some(file_path) = rfd::FileDialog::new()
                                .add_filter("PostgreSQL backups", &["dump", "backup", "tar"])
                                .add_filter("SQL scripts", &["sql"])
                                .pick_file()
                            {
                                let server = self
                                    .active_connection
                                    .as_ref()
                                    .map(|connection| {
                                        format!(
                                            "{} ({}:{})",
                                            connection.name, connection.host, connection.port
                                        )
                                    })
                                    .unwrap_or_else(|| self.host_port.clone());
                                self.backup_restore_dialog
                                    .begin_restore(db_name.clone(), server, file_path.clone());
                                self.db_worker.send(DbRequest::PreflightRestore {
                                    db_name,
                                    file_path,
                                });
                            }
                        }
                        SidebarAction::RefreshTables => {
                            self.tables.clear();
                            self.sidebar.reset_object_tree();
                            self.db_worker.send(DbRequest::FetchDatabases);
                        }
                        SidebarAction::RequestSchemas { database } => {
                            self.db_worker.send(DbRequest::FetchSchemas { database });
                        }
                        SidebarAction::RequestObjects { database, key } => {
                            self.db_worker
                                .send(DbRequest::FetchObjects { database, key });
                        }
                        SidebarAction::RefreshDatabaseTree => {
                            self.tables.clear();
                            self.sidebar.reset_object_tree();
                            self.db_worker.send(DbRequest::FetchDatabases);
                        }
                        SidebarAction::RefreshObjects { database, key } => {
                            self.db_worker
                                .send(DbRequest::FetchObjects { database, key });
                        }
                        SidebarAction::OpenSql(sql) => {
                            self.sql_editor.sql_text = sql;
                            self.active_tab = ActiveTab::SqlEditor;
                        }
                        SidebarAction::RenameObject(object) => {
                            self.rename_object_name = object.name.clone();
                            self.rename_object = Some(object);
                        }
                        SidebarAction::ConfirmDropObject(object) => {
                            let sql = object.drop_sql();
                            self.confirm_dialog = ConfirmDialogState {
                                is_open: true,
                                title: format!("Delete {}", object.kind.singular()),
                                message: format!(
                                    "Delete {} '{}'? This operation may remove dependent objects.\n\nSQL preview:\n{sql}",
                                    object.kind.singular().to_lowercase(),
                                    object.qualified_name()
                                ),
                                action: Some(ConfirmAction::DropObject { object }),
                            };
                        }
                    }
                }
            });

        // Main Central Area: Tabs and Content
        CentralPanel::default().show(ctx, |ui| {
            // Tab Header
            ui.horizontal(|ui| {
                let table_tab_label = if let Some((_, ref t)) = self.selected_table {
                    format!("📊 Table ({})", t)
                } else {
                    "📊 Table View".to_string()
                };

                if ui.selectable_label(self.active_tab == ActiveTab::TableView, table_tab_label).clicked() {
                    self.active_tab = ActiveTab::TableView;
                }

                if ui.selectable_label(self.active_tab == ActiveTab::SqlEditor, "⚡ SQL Editor").clicked() {
                    self.active_tab = ActiveTab::SqlEditor;
                }

                let schema_tab_label = if let Some((_, ref t)) = self.selected_table {
                    format!("📐 Schema ({})", t)
                } else {
                    "📐 Schema".to_string()
                };

                if ui.selectable_label(self.active_tab == ActiveTab::SchemaView, schema_tab_label).clicked() {
                    self.active_tab = ActiveTab::SchemaView;
                }

                if ui
                    .selectable_label(self.active_tab == ActiveTab::Roles, "👤 Users & Roles")
                    .clicked()
                {
                    self.active_tab = ActiveTab::Roles;
                    if self.is_connected {
                        self.db_worker.send(DbRequest::FetchRoles);
                    }
                }
                if ui
                    .selectable_label(self.active_tab == ActiveTab::Activity, "📈 Activity")
                    .clicked()
                {
                    self.active_tab = ActiveTab::Activity;
                    if self.is_connected {
                        self.request_activity_refresh();
                    }
                }
                if ui
                    .selectable_label(
                        self.active_tab == ActiveTab::SystemStats,
                        "🖥 System Stats",
                    )
                    .clicked()
                {
                    self.active_tab = ActiveTab::SystemStats;
                    if self.is_connected {
                        self.request_system_stats_refresh();
                    }
                }
                if ui
                    .selectable_label(self.active_tab == ActiveTab::HaOverview, "🟢 HA Overview")
                    .clicked()
                {
                    self.active_tab = ActiveTab::HaOverview;
                    self.ha_last_requested = None;
                    self.request_ha_refresh();
                }
            });

            ui.separator();
            ui.add_space(4.0);

            // Active Tab Body
            match self.active_tab {
                ActiveTab::TableView => {
                    let table_name_label = self.selected_table.as_ref().map(|(s, t)| format!("{}.{}", s, t));
                    let primary_key_columns: Vec<String> = self.current_columns.iter()
                        .filter(|column| column.is_primary_key).map(|column| column.name.clone()).collect();
                    let allow_insert = self.selected_table.as_ref().and_then(|(schema, table)| self.tables.iter()
                        .find(|item| item.schema == *schema && item.name == *table))
                        .map(|item| item.table_type == "BASE TABLE").unwrap_or(false);
                    if let Some(ref data) = self.current_table_data {
                        if let Some(action) = render_data_table(
                            ui,
                            &mut self.table_data_state,
                            data,
                            true,
                            table_name_label.as_deref(),
                            &primary_key_columns,
                            allow_insert,
                        ) {
                            match action {
                                DataTableAction::Refresh => {
                                    if let Some((ref s, ref t)) = self.selected_table {
                                        let offset = self.table_data_state.current_page * self.table_data_state.page_limit;
                                        self.db_worker.send(DbRequest::FetchTableData {
                                            schema: s.clone(),
                                            table: t.clone(),
                                            limit: self.table_data_state.page_limit,
                                            offset,
                                        });
                                    }
                                }
                                DataTableAction::ChangePage { limit, offset } => {
                                    if let Some((ref s, ref t)) = self.selected_table {
                                        self.db_worker.send(DbRequest::FetchTableData {
                                            schema: s.clone(),
                                            table: t.clone(),
                                            limit,
                                            offset,
                                        });
                                    }
                                }
                                DataTableAction::CopyCell(text) => {
                                    ctx.output_mut(|o| o.copied_text = text.clone());
                                    let preview = if text.len() > 30 { format!("{}...", &text[..30]) } else { text };
                                    self.show_toast(format!("Copied: {}", preview), false);
                                }
                                DataTableAction::ExportCsv => {
                                    let default_filename = self
                                        .selected_table
                                        .as_ref()
                                        .map(|(s, t)| format!("{}_{}", s, t))
                                        .unwrap_or_else(|| "export".to_string());

                                    match export_to_csv(data, &default_filename) {
                                        Ok(path) => {
                                            self.show_toast(format!("Exported to {}", path), false);
                                        }
                                        Err(e) => {
                                            if e != "Export cancelled" {
                                                self.show_toast(e, true);
                                            }
                                        }
                                    }
                                }
                                DataTableAction::SaveRow { row_index, values } => {
                                    if let (Some((schema, table)), Some(data_row)) = (&self.selected_table, data.rows.get(row_index)) {
                                        let changed: Vec<(String, EditableCell)> = values.into_iter().enumerate()
                                            .filter_map(|(idx, value)| {
                                                let original = data_row.get(idx)?;
                                                if value.is_null != original.is_null || (!value.is_null && value.text != original.text) {
                                                    Some((data.columns.get(idx)?.clone(), value))
                                                } else { None }
                                            }).collect();
                                        let keys: Vec<(String, CellValue)> = primary_key_columns.iter().filter_map(|name| {
                                            let idx = data.columns.iter().position(|column| column == name)?;
                                            Some((name.clone(), data_row.get(idx)?.clone()))
                                        }).collect();
                                        if changed.is_empty() {
                                            self.table_data_state.editing_row = None;
                                            self.table_data_state.mutation_pending = false;
                                            self.show_toast("No cell values changed", false);
                                        } else {
                                            self.db_worker.send(DbRequest::UpdateRow {
                                                schema: schema.clone(), table: table.clone(), primary_key: keys, values: changed,
                                            });
                                        }
                                    }
                                }
                                DataTableAction::InsertRow { values } => {
                                    if let Some((schema, table)) = &self.selected_table {
                                        let named_values = data.columns.iter().cloned().zip(values).collect();
                                        self.db_worker.send(DbRequest::InsertRow {
                                            schema: schema.clone(), table: table.clone(), values: named_values,
                                        });
                                    }
                                }
                                DataTableAction::DeleteRow { row_index } => {
                                    if let (Some((schema, table)), Some(data_row)) = (&self.selected_table, data.rows.get(row_index)) {
                                        let keys: Vec<(String, CellValue)> = primary_key_columns.iter().filter_map(|name| {
                                            let idx = data.columns.iter().position(|column| column == name)?;
                                            Some((name.clone(), data_row.get(idx)?.clone()))
                                        }).collect();
                                        self.confirm_dialog = ConfirmDialogState {
                                            is_open: true,
                                            title: "Delete Row".to_string(),
                                            message: format!(
                                                "Delete this row from {}.{}? This cannot be undone.\n\nSQL preview:\n{}",
                                                schema,
                                                table,
                                                delete_row_preview_sql(schema, table, &keys)
                                            ),
                                            action: Some(ConfirmAction::DeleteRow { schema: schema.clone(), table: table.clone(), primary_key: keys }),
                                        };
                                        self.table_data_state.mutation_pending = false;
                                    }
                                }
                            }
                        }
                    } else {
                        ui.vertical_centered(|ui| {
                            ui.add_space(50.0);
                            ui.label(RichText::new("Select a table from the sidebar to view data").size(15.0).color(Color32::GRAY));
                            ui.label(RichText::new("Or write a custom SQL query in the SQL Editor tab.").size(12.0).color(Color32::DARK_GRAY));
                        });
                    }
                }
                ActiveTab::SqlEditor => {
                    let previous_history = self.sql_editor.history.clone();
                    let statement_timeout_seconds = self
                        .active_connection
                        .as_ref()
                        .map(|connection| connection.statement_timeout_seconds)
                        .unwrap_or_default();
                    let lock_timeout_seconds = self
                        .active_connection
                        .as_ref()
                        .map(|connection| connection.lock_timeout_seconds)
                        .unwrap_or_default();
                    if let Some(action) = self.sql_editor.show(
                        ui,
                        &self.last_query_result,
                        &self.current_db,
                        self.is_connected,
                        self.is_busy,
                        self.sql_query_running,
                        self.transaction_open,
                        statement_timeout_seconds,
                        lock_timeout_seconds,
                        &self.tables,
                        &self.current_columns,
                    ) {
                        match action {
                            SqlEditorAction::ExecuteQuery { sql, read_only } => {
                                self.queue_sql_execution(sql, read_only);
                            }
                            SqlEditorAction::FetchMoreRows => {
                                self.sql_query_running = true;
                                self.db_worker.send(DbRequest::FetchMoreQueryRows);
                            }
                            SqlEditorAction::CancelQuery => {
                                if let Some(query_id) = self.active_sql_query_id {
                                    self.db_worker.cancel_query(query_id);
                                }
                            }
                            SqlEditorAction::CopyCell(text) => {
                                ctx.output_mut(|o| o.copied_text = text.clone());
                                let preview = if text.len() > 30 { format!("{}...", &text[..30]) } else { text };
                                self.show_toast(format!("Copied: {}", preview), false);
                            }
                            SqlEditorAction::ExportCsv => {
                                if let Some(Ok(ref data)) = self.last_query_result {
                                    match export_to_csv(data, "query_results") {
                                        Ok(path) => {
                                            self.show_toast(format!("Exported to {}", path), false);
                                        }
                                        Err(e) => {
                                            if e != "Export cancelled" {
                                                self.show_toast(e, true);
                                            }
                                        }
                                    }
                                }
                            }
                            SqlEditorAction::CopyQuery(query) => {
                                ctx.output_mut(|o| o.copied_text = query);
                                self.show_toast("Query copied to clipboard", false);
                            }
                        }
                    }
                    if self.sql_editor.history != previous_history {
                        self.config.query_history = self.sql_editor.history.clone();
                        if let Err(error) = ConfigManager::save(&self.config) {
                            self.show_toast(&error, true);
                        }
                    }
                }
                ActiveTab::SchemaView => {
                    let (schema, table) = self
                        .selected_table
                        .as_ref()
                        .map(|(s, t)| (s.as_str(), t.as_str()))
                        .unwrap_or(("public", ""));

                    if let Some(action) = render_columns_view(ui, schema, table, &self.current_columns, self.is_busy) {
                        match action {
                            ColumnsViewAction::OpenAddColumn { schema, table } => {
                                self.add_column_modal.open_for(&schema, &table);
                            }
                            ColumnsViewAction::ConfirmDropColumn { schema, table, column } => {
                                let sql = format!(
                                    "ALTER TABLE {}.{} DROP COLUMN {} CASCADE;",
                                    quote_sql_ident(&schema),
                                    quote_sql_ident(&table),
                                    quote_sql_ident(&column)
                                );
                                self.confirm_dialog = ConfirmDialogState {
                                    is_open: true,
                                    title: "Drop Column".to_string(),
                                    message: format!("Drop column '{}' from '{}.{}'?\n\nSQL preview:\n{sql}", column, schema, table),
                                    action: Some(ConfirmAction::DropColumn { schema, table, column }),
                                };
                            }
                            ColumnsViewAction::CopyName(name) => {
                                ctx.output_mut(|o| o.copied_text = name.clone());
                                self.show_toast(format!("Copied column name: {}", name), false);
                            }
                        }
                    }
                }
                ActiveTab::Roles => {
                    if !self.is_connected {
                        ui.centered_and_justified(|ui| {
                            ui.label("Connect to a PostgreSQL server to manage users and roles.");
                        });
                    } else if let Some(action) =
                        self.roles_view.render(ui, &self.roles, self.is_busy)
                    {
                        match action {
                            RolesAction::Refresh => self.db_worker.send(DbRequest::FetchRoles),
                            RolesAction::Save(form) => {
                                self.db_worker.send(DbRequest::SaveRole(form))
                            }
                            RolesAction::Drop(role_name) => {
                                let sql = format!("DROP ROLE {};", quote_sql_ident(&role_name));
                                self.confirm_dialog = ConfirmDialogState {
                                    is_open: true,
                                    title: "Drop PostgreSQL Role".to_string(),
                                    message: format!(
                                        "Drop role '{role_name}'? PostgreSQL will reject this if the role still owns objects or has privileges that must be reassigned or revoked.\n\nSQL preview:\n{sql}"
                                    ),
                                    action: Some(ConfirmAction::DropRole { role_name }),
                                };
                            }
                        }
                    }
                }
                ActiveTab::Activity => {
                    if !self.is_connected {
                        ui.centered_and_justified(|ui| {
                            ui.label("Connect to a PostgreSQL server to view activity.");
                        });
                    } else if render_activity_view(
                        ui,
                        self.activity_snapshot.as_ref(),
                        self.is_busy,
                        self.activity_updated_at,
                    ) {
                        self.request_activity_refresh();
                    }
                }
                ActiveTab::SystemStats => {
                    if !self.is_connected {
                        ui.centered_and_justified(|ui| {
                            ui.label("Connect to a PostgreSQL server to view system statistics.");
                        });
                    } else if render_system_stats_view(
                        ui,
                        self.system_stats_snapshot.as_ref(),
                        self.is_busy,
                        self.system_stats_updated_at,
                    ) {
                        self.request_system_stats_refresh();
                    }
                }
                ActiveTab::HaOverview => {
                    egui::ScrollArea::vertical()
                        .id_salt("ha_overview_content")
                        .auto_shrink([false; 2])
                        .show(ui, |ui| {
                            let nodes = self.ha_nodes();
                            let (refresh, config_changed, layout_changed, action) =
                                render_ha_overview(
                                ui,
                                &mut self.config.ha_clusters,
                                &self.config.saved_connections,
                                &nodes,
                                self.is_busy,
                                &mut self.config.ha_monitoring,
                                &self.ha_events,
                                &mut self.ha_new_cluster_name,
                                &mut self.ha_selected_connection,
                                &mut self.ha_node_tabs,
                                &mut self.ha_node_config_drafts,
                            );
                            if refresh {
                                self.request_ha_refresh();
                            }
                            if config_changed {
                                match ConfigManager::save(&self.config) {
                                    Ok(()) => {
                                        self.show_toast("HA cluster configuration saved", false)
                                    }
                                    Err(error) => self.show_toast(error, true),
                                }
                                self.ha_last_requested = None;
                                self.request_ha_refresh();
                            }
                            if layout_changed && !config_changed {
                                if let Err(error) = ConfigManager::save(&self.config) {
                                    self.show_toast(
                                        format!("Could not save HA node layout: {error}"),
                                        true,
                                    );
                                }
                            }
                            if let Some(action) = action {
                                match action {
                                    HaOverviewAction::RemoveNode {
                                        cluster_id,
                                        connection_id,
                                        node_name,
                                        cluster_name,
                                    } => {
                                        self.confirm_dialog = ConfirmDialogState {
                                            is_open: true,
                                            title: "Remove node from cluster".to_string(),
                                            message: format!(
                                                "Remove {node_name} from {cluster_name}? This only changes pg-mini's cluster grouping; it does not disconnect or modify the PostgreSQL server."
                                            ),
                                            action: Some(ConfirmAction::RemoveHaClusterNode {
                                                cluster_id,
                                                connection_id,
                                            }),
                                        };
                                    }
                                    HaOverviewAction::SaveConnectionProfile(connection) => {
                                        if let Some(saved) = self
                                            .config
                                            .saved_connections
                                            .iter_mut()
                                            .find(|saved| saved.id == connection.id)
                                        {
                                            *saved = connection;
                                            match ConfigManager::save(&self.config) {
                                                Ok(()) => self.show_toast(
                                                    "PostgreSQL connection profile saved",
                                                    false,
                                                ),
                                                Err(error) => self.show_toast(error, true),
                                            }
                                        } else {
                                            self.show_toast(
                                                "Could not save node settings: profile no longer exists",
                                                true,
                                            );
                                        }
                                    }
                                    HaOverviewAction::PromoteStandby {
                                        cluster_id,
                                        connection_id,
                                        node_name,
                                        cluster_name,
                                    } => {
                                        self.confirm_dialog = ConfirmDialogState {
                                            is_open: true,
                                            title: "Promote PostgreSQL standby".to_string(),
                                            message: format!(
                                                "Promote {node_name} in {cluster_name} to primary? You must first fence the former primary so it cannot accept writes. Promoting without fencing can create split-brain and data loss. pg-mini cannot demote or reconfigure the former primary."
                                            ),
                                            action: Some(ConfirmAction::PromoteStandby {
                                                cluster_id,
                                                connection_id,
                                                old_primary_fenced: false,
                                            }),
                                        };
                                    }
                                }
                            }
                            let connected_ids = self.connected_connection_ids();
                            let provisioning_busy = self.is_busy
                                || self.connected_servers.iter().any(|server| server.is_busy);
                            if let Some(connection_ids) = render_ha_provisioning(
                                ui,
                                &mut self.ha_provisioning,
                                &self.config.saved_connections,
                                &connected_ids,
                                provisioning_busy,
                            ) {
                                self.request_provisioning_preflight(connection_ids);
                            }
                        });
                }
            }
        });

        // Modals
        if let Some(action) = self.connection_modal.show(
            ctx,
            &mut self.config,
            self.is_connected || !self.connected_servers.is_empty(),
            self.is_busy,
        ) {
            match action {
                ConnectionModalAction::Connect { config, save_error } => {
                    if let Some(error) = save_error {
                        self.show_toast(&error, true);
                    }
                    self.connect_to_server(config);
                }
                ConnectionModalAction::ImportProfiles => {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("JSON profile file", &["json"])
                        .pick_file()
                    {
                        match std::fs::read_to_string(&path)
                            .map_err(|error| format!("Could not read profile file: {error}"))
                            .and_then(|json| crate::profile_io::import_profiles(&json))
                        {
                            Ok(profiles) => {
                                let imported_count = profiles.len();
                                if let Some(profile) = profiles.first() {
                                    self.connection_modal.current_cfg = profile.clone();
                                }
                                self.config.saved_connections.extend(profiles);
                                match ConfigManager::save(&self.config) {
                                    Ok(()) => self.show_toast(
                                        &format!(
                                            "Imported {imported_count} connection profile(s)"
                                        ),
                                        false,
                                    ),
                                    Err(error) => self.show_toast(
                                        &format!(
                                            "Imported {imported_count} profile(s) for this session, but could not save config: {error}"
                                        ),
                                        true,
                                    ),
                                }
                            }
                            Err(error) => self.show_toast(&error, true),
                        }
                    }
                }
                ConnectionModalAction::ExportProfiles { include_passwords } => {
                    match crate::profile_io::export_profiles(
                        &self.config.saved_connections,
                        include_passwords,
                    ) {
                        Ok(json) => {
                            if let Some(path) = rfd::FileDialog::new()
                                .set_file_name("pg-mini-profiles.json")
                                .add_filter("JSON profile file", &["json"])
                                .save_file()
                            {
                                match std::fs::write(path, json) {
                                    Ok(()) => self.show_toast("Profiles exported", false),
                                    Err(error) => self.show_toast(
                                        &format!("Could not write profile file: {error}"),
                                        true,
                                    ),
                                }
                            }
                        }
                        Err(error) => self.show_toast(&error, true),
                    }
                }
            }
        }

        if let Some(form) = self.add_column_modal.show(ctx, self.is_busy) {
            self.db_worker.send(DbRequest::AddColumn(form));
        }

        if let Some(form) = self.create_table_modal.show(ctx, self.is_busy) {
            self.db_worker.send(DbRequest::CreateTable(form));
        }

        if let Some(sql) = self.object_ddl_modal.show(ctx, self.is_busy, &self.roles) {
            self.queue_ddl_execution(sql, "Review this schema change before execution.");
        }

        if let Some(action) = render_confirm_dialog(ctx, &mut self.confirm_dialog, self.is_busy) {
            match action {
                ConfirmAction::DropTable { schema, table } => {
                    self.db_worker.send(DbRequest::DropTable { schema, table });
                }
                ConfirmAction::TruncateTable { schema, table } => {
                    self.db_worker
                        .send(DbRequest::TruncateTable { schema, table });
                }
                ConfirmAction::DropColumn {
                    schema,
                    table,
                    column,
                } => {
                    self.db_worker.send(DbRequest::DropColumn {
                        schema,
                        table,
                        column,
                    });
                }
                ConfirmAction::DropDatabase { db_name } => {
                    self.db_worker.send(DbRequest::DropDatabase { db_name });
                }
                ConfirmAction::DropRole { role_name } => {
                    self.db_worker.send(DbRequest::DropRole(role_name));
                }
                ConfirmAction::ExecuteSql { sql, read_only } => {
                    self.submit_sql_execution(sql, read_only);
                }
                ConfirmAction::ExecuteDdl(sql) => {
                    self.db_worker.send(DbRequest::ExecuteDdl(sql));
                }
                ConfirmAction::SwitchDatabaseWithOpenTransaction { db_name } => {
                    self.db_worker.send(DbRequest::SwitchDatabase(db_name));
                }
                ConfirmAction::DisconnectWithOpenTransaction => {
                    self.db_worker.send(DbRequest::Disconnect);
                }
                ConfirmAction::DropObject { object } => {
                    self.db_worker.send(DbRequest::DropObject(object));
                }
                ConfirmAction::DeleteRow {
                    schema,
                    table,
                    primary_key,
                } => {
                    self.table_data_state.mutation_pending = true;
                    self.db_worker.send(DbRequest::DeleteRow {
                        schema,
                        table,
                        primary_key,
                    });
                }
                ConfirmAction::RemoveHaClusterNode {
                    cluster_id,
                    connection_id,
                } => {
                    if let Some(cluster) = self
                        .config
                        .ha_clusters
                        .iter_mut()
                        .find(|cluster| cluster.id == cluster_id)
                    {
                        cluster.connection_ids.retain(|id| id != &connection_id);
                        cluster.node_positions.remove(&connection_id);
                        match ConfigManager::save(&self.config) {
                            Ok(()) => self.show_toast("Node removed from cluster", false),
                            Err(error) => self.show_toast(error, true),
                        }
                    }
                }
                ConfirmAction::PromoteStandby {
                    cluster_id,
                    connection_id,
                    old_primary_fenced,
                } => {
                    self.request_standby_promotion(&cluster_id, &connection_id, old_primary_fenced)
                }
            }
        }

        if let Some(action) = self.backup_restore_dialog.show(ctx, self.is_busy) {
            match action {
                BackupRestoreAction::RunBackup {
                    database,
                    file_path,
                } => {
                    self.db_worker.send(DbRequest::RunBackup {
                        db_name: database,
                        file_path,
                    });
                }
                BackupRestoreAction::RunRestore {
                    database,
                    file_path,
                    clean_before_restore,
                    selected_entries,
                } => {
                    self.db_worker.send(DbRequest::RunRestore {
                        db_name: database,
                        file_path,
                        clean_before_restore,
                        selected_entries,
                    });
                }
            }
        }

        if self.close_transaction_warning {
            let mut keep_open = true;
            egui::Window::new("Open transaction")
                .collapsible(false)
                .resizable(false)
                .open(&mut keep_open)
                .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .show(ctx, |ui| {
                    ui.label(
                        "One or more connected sessions have an open transaction. Closing pg-mini will close those connections and PostgreSQL will roll back uncommitted changes.",
                    );
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.button("Stay in pg-mini").clicked() {
                            self.close_transaction_warning = false;
                        }
                        if ui.button("Close anyway").clicked() {
                            self.close_transaction_warning = false;
                            if self.backup_restore_dialog.is_running() {
                                self.close_backup_restore_warning = true;
                            } else {
                                self.allow_close_after_transaction_warning = true;
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                        }
                    });
                });
            self.close_transaction_warning &= keep_open;
        }

        if self.close_backup_restore_warning {
            let mut keep_open = true;
            egui::Window::new("Backup or restore in progress")
                .collapsible(false)
                .resizable(false)
                .open(&mut keep_open)
                .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .show(ctx, |ui| {
                    ui.label(
                        "Wait for the backup or restore to finish before closing pg-mini. Closing now could interrupt the operation and leave a partial backup or restore.",
                    );
                    ui.add_space(10.0);
                    if ui.button("Return to operation").clicked() {
                        self.close_backup_restore_warning = false;
                    }
                });
            self.close_backup_restore_warning &=
                keep_open && self.backup_restore_dialog.is_running();
        }

        if let Some(object) = self.rename_object.clone() {
            let mut keep_open = true;
            let mut submit_rename = false;
            let mut cancel_rename = false;
            egui::Window::new(format!("Rename {}", object.kind.singular()))
                .collapsible(false)
                .resizable(false)
                .open(&mut keep_open)
                .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .show(ctx, |ui| {
                    ui.label(format!("Rename '{}':", object.qualified_name()));
                    ui.text_edit_singleline(&mut self.rename_object_name);
                    ui.horizontal(|ui| {
                        if ui.button("Cancel").clicked() {
                            cancel_rename = true;
                        }
                        if ui
                            .add_enabled(
                                !self.is_busy && !self.rename_object_name.trim().is_empty(),
                                egui::Button::new("Rename"),
                            )
                            .clicked()
                        {
                            submit_rename = true;
                        }
                    });
                });
            if submit_rename || cancel_rename {
                keep_open = false;
            }
            if submit_rename {
                let new_name = self.rename_object_name.trim();
                if let Some(sql) = object.rename_sql(new_name) {
                    self.queue_ddl_execution(
                        sql,
                        &format!("Rename {} '{}'.", object.kind.singular(), object.name),
                    );
                } else {
                    self.show_toast(
                        format!("Renaming {} is not supported", object.kind.singular()),
                        true,
                    );
                }
                keep_open = false;
            }
            if !keep_open {
                self.rename_object = None;
            }
        }

        if self.show_insert_error_details {
            let mut keep_open = true;
            let mut copy_details = false;
            egui::Window::new("Insert Error Details")
                .collapsible(false)
                .resizable(true)
                .open(&mut keep_open)
                .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .show(ctx, |ui| {
                    ui.label(
                        "The row could not be inserted. Review the command and PostgreSQL diagnostic below.",
                    );
                    ui.add_space(8.0);
                    if let Some(details) = &self.insert_error_details {
                        let mut details = details.clone();
                        egui::ScrollArea::vertical()
                            .max_height(420.0)
                            .show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::multiline(&mut details)
                                        .font(egui::TextStyle::Monospace)
                                        .desired_width(680.0)
                                        .desired_rows(18)
                                        .interactive(false),
                                );
                            });
                        if ui.button("Copy error details").clicked() {
                            copy_details = true;
                        }
                    }
                });
            if copy_details {
                if let Some(details) = &self.insert_error_details {
                    ctx.output_mut(|output| output.copied_text = details.clone());
                }
            }
            self.show_insert_error_details = keep_open;
        }

        // About Modal
        if self.show_about {
            egui::Window::new("ℹ About pg-mini")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .show(ctx, |ui| {
                    ui.set_min_width(340.0);
                    ui.heading(concat!("⚡ pg-mini v", env!("CARGO_PKG_VERSION")));
                    ui.label("Ultra-lightweight native PostgreSQL manager.");
                    ui.add_space(8.0);
                    ui.label("Built with Rust + egui/eframe + tokio-postgres.");
                    ui.label("• Zero web engine or Electron overhead");
                    ui.label("• Tiny memory footprint (~30MB RAM)");
                    ui.label("• Instant startup & async query execution");
                    ui.add_space(12.0);
                    ui.separator();

                    
                    // Update information
                    if let Some(update_info) = &self.config.update_info {
                        ui.add_space(8.0);
                        if update_info.has_update {
                            ui.colored_label(egui::Color32::from_rgb(220, 180, 50), format!("🔔 Update available: v{}", update_info.latest_version));
                            ui.label(concat!("Current version: v", env!("CARGO_PKG_VERSION")));
                            if ui.link("View release notes").clicked() {
                                let _ = open::that(&update_info.release_url);
                            }
                        } else {
                            ui.colored_label(egui::Color32::from_rgb(100, 220, 100), "✓ You are running the latest version");
                            ui.label(concat!("Current version: v", env!("CARGO_PKG_VERSION")));
                        }
                        if let Some(checked_at) = &update_info.checked_at {
                            if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(checked_at) {
                                ui.label(format!("Last checked: {}", dt.format("%Y-%m-%d %H:%M UTC")));
                            }
                        }
                        ui.add_space(8.0);
                        ui.separator();
                    }

                    // Update settings and manual check
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let mut check_enabled = self.config.check_for_updates;
                        if ui.checkbox(&mut check_enabled, "Check for updates automatically on startup").changed() {
                            self.config.check_for_updates = check_enabled;
                            let _ = ConfigManager::save(&self.config);
                        }
                    });
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let checking = self.update_check_receiver.is_some();
                        let button_text = if checking {
                            "Checking for Updates..."
                        } else {
                            "🔍 Check for Updates Now"
                        };
                        if ui
                            .add_enabled(!checking, egui::Button::new(button_text))
                            .clicked()
                        {
                            self.update_check_receiver =
                                Some(update::spawn_update_check(self.config.clone(), true));
                        }
                        if ui.button("Open Releases Page").clicked() {
                            let _ = open::that("https://github.com/iamaer4fa/pg-mini/releases");
                        }
                    });

                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("Close").clicked() {
                                self.show_about = false;
                            }
                        });
                    });
                });
        }
    }
}
