use crate::ha::{
    HaCluster, HaEventSeverity, HaMonitoringConfig, HaNode, HaNodePosition, HaStatusChange,
    NodeRole, PrimaryStandbyStatus, ReplicationStatus, WalReceiverStatus,
};
use crate::models::ConnectionConfig;
use egui::{Color32, RichText, Ui};
use std::collections::HashMap;
use std::time::Duration;

const HA_NODE_CARD_WIDTH: f32 = 360.0;
const HA_NODE_CARD_HEIGHT: f32 = 620.0;
const HA_NODE_GAP_X: i32 = 60;
const HA_NODE_GAP_Y: i32 = 440;
const HA_CANVAS_PADDING: f32 = 32.0;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum HaNodeTab {
    #[default]
    Status,
    Connection,
}

pub enum HaOverviewAction {
    RemoveNode {
        cluster_id: String,
        connection_id: String,
        node_name: String,
        cluster_name: String,
    },
    SaveConnectionProfile(ConnectionConfig),
    PromoteStandby {
        cluster_id: String,
        connection_id: String,
        node_name: String,
        cluster_name: String,
    },
}

pub fn render_ha_overview(
    ui: &mut Ui,
    clusters: &mut Vec<HaCluster>,
    saved_connections: &[ConnectionConfig],
    nodes: &[HaNode],
    is_busy: bool,
    monitoring: &mut HaMonitoringConfig,
    events: &std::collections::VecDeque<HaStatusChange>,
    new_cluster_name: &mut String,
    selected_connection: &mut Option<String>,
    node_tabs: &mut HashMap<String, HaNodeTab>,
    node_config_drafts: &mut HashMap<String, ConnectionConfig>,
) -> (bool, bool, bool, Option<HaOverviewAction>) {
    let mut refresh = false;
    let mut config_changed = false;
    let mut layout_changed = false;
    let mut action = None;
    ui.horizontal(|ui| {
        ui.heading("High Availability Overview");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add_enabled(!is_busy, egui::Button::new("↻ Refresh"))
                .clicked()
            {
                refresh = true;
            }
        });
    });
    ui.label(
        RichText::new(
            "Group saved connections into clusters. Membership is verified only when PostgreSQL metadata supports it.",
        )
        .small()
        .color(Color32::GRAY),
    );
    ui.separator();

    ui.collapsing("Monitoring settings", |ui| {
        ui.horizontal(|ui| {
            ui.label("Refresh every");
            let before = monitoring.refresh_interval_seconds;
            ui.add(
                egui::DragValue::new(&mut monitoring.refresh_interval_seconds)
                    .range(5..=300)
                    .suffix(" s"),
            );
            config_changed |= before != monitoring.refresh_interval_seconds;
            ui.label("Mark stale after");
            let before = monitoring.stale_after_seconds;
            ui.add(
                egui::DragValue::new(&mut monitoring.stale_after_seconds)
                    .range(15..=3600)
                    .suffix(" s"),
            );
            config_changed |= before != monitoring.stale_after_seconds;
        });
        ui.horizontal(|ui| {
            let before = monitoring.alert_on_lag;
            ui.checkbox(
                &mut monitoring.alert_on_lag,
                "Alert when reported lag exceeds",
            );
            config_changed |= before != monitoring.alert_on_lag;
            let before = monitoring.lag_threshold_seconds;
            ui.add_enabled(
                monitoring.alert_on_lag,
                egui::DragValue::new(&mut monitoring.lag_threshold_seconds)
                    .range(0.1..=3600.0)
                    .speed(0.5)
                    .suffix(" s"),
            );
            config_changed |= before != monitoring.lag_threshold_seconds;
        });
        let before = monitoring.alert_on_status_check_failure;
        ui.checkbox(
            &mut monitoring.alert_on_status_check_failure,
            "Record an alert when an HA status check fails",
        );
        config_changed |= before != monitoring.alert_on_status_check_failure;
        monitoring.refresh_interval_seconds = monitoring.refresh_interval_seconds.clamp(5, 300);
        monitoring.stale_after_seconds = monitoring.stale_after_seconds.clamp(15, 3600);
        if !monitoring.lag_threshold_seconds.is_finite() {
            monitoring.lag_threshold_seconds = 10.0;
        }
        monitoring.lag_threshold_seconds = monitoring.lag_threshold_seconds.clamp(0.1, 3600.0);
    });

    ui.horizontal(|ui| {
        ui.label("New cluster:");
        ui.add(
            egui::TextEdit::singleline(new_cluster_name)
                .hint_text("Cluster name")
                .desired_width(180.0),
        );
        if ui
            .add_enabled(
                !new_cluster_name.trim().is_empty(),
                egui::Button::new("Create cluster"),
            )
            .clicked()
        {
            clusters.push(HaCluster {
                id: uuid::Uuid::new_v4().to_string(),
                name: new_cluster_name.trim().to_string(),
                connection_ids: Vec::new(),
                node_positions: HashMap::new(),
            });
            new_cluster_name.clear();
            *selected_connection = None;
            config_changed = true;
        }
    });

    if clusters.is_empty() {
        ui.add_space(10.0);
        ui.label("Create a cluster, then associate saved server connections with it.");
        if saved_connections.is_empty() {
            ui.label("No saved connections are available.");
        }
    } else {
        egui::ScrollArea::vertical()
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                let mut remove_cluster = None;
                for cluster in clusters.iter_mut() {
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        ui.heading(&cluster.name);
                        if ui.small_button("Remove cluster").clicked() {
                            remove_cluster = Some(cluster.id.clone());
                        }
                    });

                    {
                        let available: Vec<_> = saved_connections
                            .iter()
                            .filter(|connection| !cluster.connection_ids.contains(&connection.id))
                            .collect();
                        if !available.is_empty() {
                            if selected_connection.as_ref().is_none_or(|selected| {
                                !available
                                    .iter()
                                    .any(|connection| &connection.id == selected)
                            }) {
                                *selected_connection = Some(available[0].id.clone());
                            }
                            ui.horizontal(|ui| {
                                let selected_label = selected_connection
                                    .as_ref()
                                    .and_then(|id| {
                                        available.iter().find(|connection| &connection.id == id)
                                    })
                                    .map(|connection| connection.name.as_str())
                                    .unwrap_or("Select saved connection");
                                egui::ComboBox::from_id_salt((
                                    "ha_cluster_connection",
                                    &cluster.id,
                                ))
                                .selected_text(selected_label)
                                .show_ui(ui, |ui| {
                                    for connection in &available {
                                        ui.selectable_value(
                                            selected_connection,
                                            Some(connection.id.clone()),
                                            &connection.name,
                                        );
                                    }
                                });
                                if ui.button("Add node").clicked()
                                    && let Some(connection_id) = selected_connection.clone()
                                    && available
                                        .iter()
                                        .any(|connection| connection.id == connection_id)
                                {
                                    cluster.connection_ids.push(connection_id);
                                    config_changed = true;
                                }
                            });
                        } else {
                            ui.label(
                                RichText::new("All saved connections are already in this cluster.")
                                    .small()
                                    .color(Color32::GRAY),
                            );
                        }
                    }

                    if cluster.connection_ids.is_empty() {
                        ui.label("No nodes have been associated with this cluster.");
                    }
                    let has_node_cards = cluster.connection_ids.iter().any(|connection_id| {
                        nodes
                            .iter()
                            .any(|node| &node.connection_id == connection_id)
                            && saved_connections
                                .iter()
                                .any(|connection| &connection.id == connection_id)
                    });
                    if has_node_cards {
                        ui.label(
                            RichText::new(
                                "Drag a node by its title bar or body to rearrange it. Curves show verified PostgreSQL replication paths.",
                            )
                            .small()
                            .color(Color32::GRAY),
                        );
                    for (index, connection_id) in cluster.connection_ids.iter().enumerate() {
                        if let Some(node) = nodes
                            .iter()
                            .find(|node| &node.connection_id == connection_id)
                        {
                            let default_position =
                                default_node_position(index, cluster, node, nodes);
                            cluster
                                .node_positions
                                .entry(connection_id.clone())
                                .or_insert(default_position);
                        }
                    }

                    let edges = verified_replication_edges(
                        cluster,
                        nodes,
                        monitoring.stale_after_seconds,
                    );
                    let max_x = cluster
                        .connection_ids
                        .iter()
                        .filter_map(|id| cluster.node_positions.get(id))
                        .map(|position| position.x.max(0) as f32)
                        .fold(0.0_f32, f32::max);
                    let max_y = cluster
                        .connection_ids
                        .iter()
                        .filter_map(|id| cluster.node_positions.get(id))
                        .map(|position| position.y.max(0) as f32)
                        .fold(0.0_f32, f32::max);
                    let available_width = ui.available_width();
                    let canvas_size = egui::vec2(
                        available_width.max(
                            max_x + HA_NODE_CARD_WIDTH + HA_CANVAS_PADDING,
                        ),
                        max_y + HA_NODE_CARD_HEIGHT + HA_CANVAS_PADDING,
                    );
                    egui::ScrollArea::horizontal()
                        .id_salt(("ha_node_canvas", &cluster.id))
                        .show(ui, |ui| {
                            let (canvas_rect, _) =
                                ui.allocate_exact_size(canvas_size, egui::Sense::hover());
                            let painter = ui.painter_at(canvas_rect);
                            draw_canvas_background(&painter, canvas_rect, ui.visuals());
                            draw_replication_edges(
                                &painter,
                                canvas_rect,
                                &edges,
                                &cluster.node_positions,
                            );

                            let mut canvas_ui = ui.new_child(
                                egui::UiBuilder::new()
                                    .max_rect(canvas_rect)
                                    .layout(egui::Layout::top_down(egui::Align::Min)),
                            );
                            let cluster_nodes: Vec<_> = cluster
                                .connection_ids
                                .iter()
                                .filter_map(|id| nodes.iter().find(|node| &node.connection_id == id))
                                .collect();
                            for connection_id in &cluster.connection_ids {
                                let Some(node) = cluster_nodes
                                    .iter()
                                    .find(|node| &node.connection_id == connection_id)
                                else {
                                    continue;
                                };
                                let Some(connection) = saved_connections
                                    .iter()
                                    .find(|connection| &connection.id == connection_id)
                                else {
                                    continue;
                                };
                                let Some(position) = cluster.node_positions.get(connection_id)
                                else {
                                    continue;
                                };
                                let position = *position;
                                let other_primary_is_online = cluster_nodes.iter().any(|other| {
                                    other.connection_id != node.connection_id
                                        && node_is_fresh(other, monitoring.stale_after_seconds)
                                        && other
                                            .status
                                            .as_ref()
                                            .is_some_and(|status| status.role == NodeRole::Primary)
                                });
                                let card_rect = egui::Rect::from_min_size(
                                    canvas_rect.min
                                        + egui::vec2(position.x as f32, position.y as f32),
                                    egui::vec2(HA_NODE_CARD_WIDTH, HA_NODE_CARD_HEIGHT),
                                );
                                let response = canvas_ui.allocate_new_ui(
                                    egui::UiBuilder::new()
                                        .max_rect(card_rect)
                                        .layout(egui::Layout::top_down(egui::Align::Min)),
                                    |ui| {
                                        let tab = node_tabs
                                            .entry(node.connection_id.clone())
                                            .or_default();
                                        render_node(
                                            ui,
                                            node,
                                            connection,
                                            monitoring.stale_after_seconds,
                                            tab,
                                            node_config_drafts,
                                            &cluster.id,
                                            &cluster.name,
                                            other_primary_is_online,
                                        )
                                    },
                                );
                                let (node_action, drag_delta, drag_stopped) = response.inner;
                                if node_action.is_some() {
                                    action = node_action;
                                }
                                if let Some(position) =
                                    cluster.node_positions.get_mut(connection_id)
                                {
                                    if drag_delta != egui::Vec2::ZERO {
                                        position.x = (position.x as f32 + drag_delta.x)
                                            .round()
                                            .max(16.0) as i32;
                                        position.y = (position.y as f32 + drag_delta.y)
                                            .round()
                                            .max(16.0) as i32;
                                    }
                                    layout_changed |= drag_stopped;
                                }
                            }
                        });
                    }
                    for connection_id in &cluster.connection_ids {
                        if !nodes
                            .iter()
                            .any(|node| &node.connection_id == connection_id)
                            && let Some(connection) = saved_connections
                                .iter()
                                .find(|connection| &connection.id == connection_id)
                        {
                            ui.label(format!(
                                "{} — connection profile unavailable",
                                connection.name
                            ));
                        }
                    }

                    ui.separator();
                }

                if let Some(cluster_id) = remove_cluster {
                    clusters.retain(|cluster| cluster.id != cluster_id);
                    config_changed = true;
                }
            });
    }

    ui.label(
        RichText::new(
            "A saved profile that is not connected is shown as Not connected; pg-mini has not tested reachability. Topology is never inferred from hostnames alone.",
        )
        .small()
        .color(Color32::GRAY),
    );
    ui.separator();
    ui.label(RichText::new("Recent status changes").strong());
    if events.is_empty() {
        ui.label(RichText::new("No status changes recorded this session.").color(Color32::GRAY));
    } else {
        for event in events.iter().take(20) {
            let color = match event.severity {
                HaEventSeverity::Info => Color32::LIGHT_BLUE,
                HaEventSeverity::Warning => Color32::YELLOW,
                HaEventSeverity::Critical => Color32::LIGHT_RED,
            };
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("{}s ago", event.occurred_at.elapsed().as_secs()))
                        .small()
                        .color(Color32::GRAY),
                );
                ui.label(RichText::new(&event.message).color(color));
            });
        }
    }
    ui.label(
        RichText::new(
            "pg-mini is a desktop monitor. These alerts and history are available only while the application is running and are not a substitute for server-side monitoring.",
        )
        .small()
        .color(Color32::GRAY),
    );
    (refresh, config_changed, layout_changed, action)
}

fn render_node(
    ui: &mut Ui,
    node: &HaNode,
    connection: &ConnectionConfig,
    stale_after_seconds: u64,
    tab: &mut HaNodeTab,
    drafts: &mut HashMap<String, ConnectionConfig>,
    cluster_id: &str,
    cluster_name: &str,
    other_primary_is_online: bool,
) -> (Option<HaOverviewAction>, egui::Vec2, bool) {
    let role = node
        .status
        .as_ref()
        .map(|status| status.role.label())
        .unwrap_or("Role unknown");
    let connection_state = if node.is_connected && node.error.is_none() {
        "Connected"
    } else if node.is_connected {
        "Status check failed"
    } else {
        "Not connected"
    };
    let mut action = None;
    let mut discard_draft = false;
    let mut drag = HaNodeDrag::default();

    let background_drag = ui.interact(
        ui.max_rect().shrink(1.0),
        ui.make_persistent_id(("ha_node_drag", &node.connection_id)),
        egui::Sense::drag(),
    );
    drag.record(ui, &background_drag);

    ui.set_max_width(HA_NODE_CARD_WIDTH);
    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
    ui.group(|ui| {
        ui.set_width(HA_NODE_CARD_WIDTH - 12.0);
        let title_bar_shape = ui.painter().add(egui::Shape::Noop);
        let title_bar_fill = ui.visuals().widgets.inactive.bg_fill;
        let id = ui.make_persistent_id(("ha_node", &node.connection_id));
        let header =
            egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true)
                .show_header(ui, |ui| {
                    add_draggable_label_widget(
                        ui,
                        egui::Label::new(RichText::new(&node.name).strong()).truncate(),
                        &mut drag,
                    )
                    .on_hover_text(&node.name);
                    let state = format!("{role} · {connection_state}");
                    add_draggable_label_widget(
                        ui,
                        egui::Label::new(RichText::new(&state).small()).truncate(),
                        &mut drag,
                    )
                    .on_hover_text(state);
                    ui.menu_button("More", |ui| {
                        if ui.button("Remove from cluster…").clicked() {
                            action = Some(HaOverviewAction::RemoveNode {
                                cluster_id: cluster_id.to_string(),
                                connection_id: node.connection_id.clone(),
                                node_name: node.name.clone(),
                                cluster_name: cluster_name.to_string(),
                            });
                            ui.close_menu();
                        }
                    });
                });
        let (_, header_response, _) = header.body(|ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(tab, HaNodeTab::Status, "Status");
                ui.selectable_value(tab, HaNodeTab::Connection, "Connection");
            });
            ui.separator();

            match tab {
                HaNodeTab::Status => {
                    render_node_status(
                        ui,
                        node,
                        stale_after_seconds,
                        cluster_id,
                        cluster_name,
                        other_primary_is_online,
                        &mut action,
                        &mut drag,
                    );
                }
                HaNodeTab::Connection => {
                    if let Some(edit_action) =
                        render_connection_settings(ui, connection, drafts, &mut drag)
                    {
                        match edit_action {
                            ProfileEditAction::Save(updated) => {
                                discard_draft = true;
                                action = Some(HaOverviewAction::SaveConnectionProfile(updated));
                            }
                            ProfileEditAction::Discard => discard_draft = true,
                        }
                    }
                }
            }
        });
        ui.painter().set(
            title_bar_shape,
            egui::Shape::rect_filled(
                header_response.response.rect,
                egui::Rounding::same(3.0),
                title_bar_fill,
            ),
        );
    });

    if discard_draft {
        drafts.remove(&node.connection_id);
    }
    (action, drag.delta, drag.stopped)
}

#[derive(Default)]
struct HaNodeDrag {
    delta: egui::Vec2,
    stopped: bool,
}

impl HaNodeDrag {
    fn record(&mut self, ui: &Ui, response: &egui::Response) {
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        if response.dragged() {
            self.delta = response.drag_delta();
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
        self.stopped |= response.drag_stopped();
    }
}

fn add_draggable_label(
    ui: &mut Ui,
    text: impl Into<egui::WidgetText>,
    drag: &mut HaNodeDrag,
) -> egui::Response {
    add_draggable_label_widget(ui, egui::Label::new(text), drag)
}

fn add_draggable_label_widget(
    ui: &mut Ui,
    label: egui::Label,
    drag: &mut HaNodeDrag,
) -> egui::Response {
    let response = ui.add(label.sense(egui::Sense::drag()));
    drag.record(ui, &response);
    response
}

fn render_node_status(
    ui: &mut Ui,
    node: &HaNode,
    stale_after_seconds: u64,
    cluster_id: &str,
    cluster_name: &str,
    other_primary_is_online: bool,
    action: &mut Option<HaOverviewAction>,
    drag: &mut HaNodeDrag,
) {
    let endpoint = format!("Endpoint: {} / {}", node.host_port, node.database);
    add_draggable_label_widget(ui, egui::Label::new(endpoint.clone()).truncate(), drag)
        .on_hover_text(endpoint);
    ui.horizontal(|ui| {
        if let Some(updated) = node.last_updated {
            let age = updated.elapsed();
            if age >= Duration::from_secs(stale_after_seconds) {
                add_draggable_label(
                    ui,
                    RichText::new(format!("STALE — updated {}s ago", age.as_secs()))
                        .small()
                        .color(Color32::YELLOW),
                    drag,
                );
            } else {
                add_draggable_label(
                    ui,
                    RichText::new(format!("Updated {}s ago", age.as_secs()))
                        .small()
                        .color(Color32::GRAY),
                    drag,
                );
            }
        } else if node.is_refreshing {
            add_draggable_label(
                ui,
                RichText::new("Checking...").small().color(Color32::YELLOW),
                drag,
            );
        } else {
            add_draggable_label(
                ui,
                RichText::new("Not checked").small().color(Color32::GRAY),
                drag,
            );
        }
        if node.is_connected && node.error.is_none() {
            add_draggable_label(
                ui,
                RichText::new("Connected").color(Color32::LIGHT_GREEN),
                drag,
            );
        } else if node.is_connected {
            add_draggable_label(
                ui,
                RichText::new("Status check failed").color(Color32::YELLOW),
                drag,
            );
        } else {
            add_draggable_label(
                ui,
                RichText::new("Not connected").color(Color32::GRAY),
                drag,
            );
        }
    });
    if let Some(error) = &node.error {
        add_draggable_label_widget(
            ui,
            egui::Label::new(RichText::new(error).color(Color32::YELLOW)).truncate(),
            drag,
        )
        .on_hover_text(error);
    }
    match &node.status {
        Some(status) => {
            let role_color = match status.role {
                NodeRole::Primary => Color32::from_rgb(100, 220, 130),
                NodeRole::Standby => Color32::from_rgb(100, 180, 255),
            };
            add_draggable_label(
                ui,
                RichText::new(status.role.label())
                    .color(role_color)
                    .strong(),
                drag,
            );
            if let Some(identifier) = &status.system_identifier {
                let identifier = format!("Cluster system identifier: {identifier}");
                add_draggable_label_widget(
                    ui,
                    egui::Label::new(identifier.clone()).truncate(),
                    drag,
                )
                .on_hover_text(identifier);
            } else if let Some(error) = &status.system_identifier_error {
                let message = format!("Cluster identifier unknown: {error}");
                add_draggable_label_widget(
                    ui,
                    egui::Label::new(RichText::new(&message).small().color(Color32::YELLOW))
                        .truncate(),
                    drag,
                )
                .on_hover_text(message);
            }
            match &status.replication {
                ReplicationStatus::Primary { standbys } => {
                    primary_standby_details(ui, standbys, drag);
                }
                ReplicationStatus::Standby { receiver } => {
                    if let Some(receiver) = receiver {
                        wal_receiver_details(ui, receiver, drag);
                    } else {
                        add_draggable_label(ui, "WAL receiver: none reported", drag);
                    }
                }
                ReplicationStatus::Unknown { reason } => {
                    add_draggable_label(
                        ui,
                        RichText::new(format!("Replication status unknown: {reason}"))
                            .color(Color32::YELLOW),
                        drag,
                    );
                }
            }
            if status.role == NodeRole::Standby {
                let fresh = node.last_updated.is_some_and(|updated| {
                    updated.elapsed() < Duration::from_secs(stale_after_seconds)
                });
                let can_promote =
                    node.is_connected && node.error.is_none() && fresh && !other_primary_is_online;
                if ui
                    .add_enabled(can_promote, egui::Button::new("Promote standby…"))
                    .on_disabled_hover_text(if other_primary_is_online {
                        "Another reachable primary is reporting in this cluster. Fence it before failover."
                    } else {
                        "Promotion requires a fresh status check on a connected standby."
                    })
                    .clicked()
                {
                    *action = Some(HaOverviewAction::PromoteStandby {
                        cluster_id: cluster_id.to_string(),
                        connection_id: node.connection_id.clone(),
                        node_name: node.name.clone(),
                        cluster_name: cluster_name.to_string(),
                    });
                }
                if other_primary_is_online {
                    add_draggable_label(
                        ui,
                        RichText::new("Promotion is disabled while another primary is reachable.")
                            .small()
                            .color(Color32::YELLOW),
                        drag,
                    );
                }
            } else {
                add_draggable_label(
                    ui,
                    RichText::new(
                        "A primary cannot be demoted through PostgreSQL SQL alone; server reconfiguration is required.",
                    )
                    .small()
                    .color(Color32::GRAY),
                    drag,
                );
            }
        }
        None if node.is_connected => {
            add_draggable_label(
                ui,
                RichText::new("Role unknown").color(Color32::YELLOW),
                drag,
            );
        }
        None => {
            add_draggable_label(ui, RichText::new("Role unknown").color(Color32::GRAY), drag);
        }
    }
}

enum ProfileEditAction {
    Save(ConnectionConfig),
    Discard,
}

fn render_connection_settings(
    ui: &mut Ui,
    connection: &ConnectionConfig,
    drafts: &mut HashMap<String, ConnectionConfig>,
    drag: &mut HaNodeDrag,
) -> Option<ProfileEditAction> {
    let draft = drafts
        .entry(connection.id.clone())
        .or_insert_with(|| connection.clone());
    add_draggable_label(
        ui,
        RichText::new(
            "Changes apply to the saved PostgreSQL profile; reconnect to use updated connection settings.",
        )
        .small()
        .color(Color32::GRAY),
        drag,
    );
    add_draggable_label(
        ui,
        RichText::new(
            "These are PostgreSQL credentials, not OS sudo credentials. The password is saved with this profile.",
        )
        .small()
        .color(Color32::GRAY),
        drag,
    );
    egui::Grid::new(("ha_node_connection", &connection.id))
        .num_columns(2)
        .spacing([10.0, 6.0])
        .show(ui, |ui| {
            add_draggable_label(ui, "Profile name", drag);
            ui.text_edit_singleline(&mut draft.name);
            ui.end_row();

            add_draggable_label(ui, "Host", drag);
            ui.text_edit_singleline(&mut draft.host);
            ui.end_row();

            add_draggable_label(ui, "Port", drag);
            ui.add(egui::DragValue::new(&mut draft.port).range(1..=u16::MAX));
            ui.end_row();

            add_draggable_label(ui, "Database", drag);
            ui.text_edit_singleline(&mut draft.database);
            ui.end_row();

            add_draggable_label(ui, "Username", drag);
            ui.text_edit_singleline(&mut draft.username);
            ui.end_row();

            add_draggable_label(ui, "Password", drag);
            ui.add(egui::TextEdit::singleline(&mut draft.password).password(true));
            ui.end_row();

            add_draggable_label(ui, "TLS", drag);
            egui::ComboBox::from_id_salt(("ha_node_tls_mode", &connection.id))
                .selected_text(draft.tls_mode.label())
                .show_ui(ui, |ui| {
                    for mode in [
                        crate::models::TlsMode::Disable,
                        crate::models::TlsMode::Prefer,
                        crate::models::TlsMode::Require,
                    ] {
                        ui.selectable_value(&mut draft.tls_mode, mode, mode.label());
                    }
                });
            ui.end_row();

            if draft.tls_mode != crate::models::TlsMode::Disable {
                add_draggable_label(ui, "CA certificate path", drag);
                ui.text_edit_singleline(&mut draft.tls_root_cert);
                ui.end_row();
            }

            add_draggable_label(ui, "Statement timeout", drag);
            ui.add(
                egui::DragValue::new(&mut draft.statement_timeout_seconds)
                    .range(0..=86_400)
                    .suffix(" s"),
            );
            ui.end_row();

            add_draggable_label(ui, "Lock timeout", drag);
            ui.add(
                egui::DragValue::new(&mut draft.lock_timeout_seconds)
                    .range(0..=86_400)
                    .suffix(" s"),
            );
            ui.end_row();
        });

    let mut action = None;
    ui.horizontal(|ui| {
        if ui
            .add_enabled(*draft != *connection, egui::Button::new("Save profile"))
            .clicked()
        {
            action = Some(ProfileEditAction::Save(draft.clone()));
        }
        if ui.button("Discard changes").clicked() {
            action = Some(ProfileEditAction::Discard);
        }
    });
    action
}

#[derive(Debug)]
struct ReplicationEdge {
    from_connection_id: String,
    to_connection_id: String,
    label: String,
    is_streaming: bool,
}

fn node_is_fresh(node: &HaNode, stale_after_seconds: u64) -> bool {
    node.is_connected
        && node.error.is_none()
        && node
            .last_updated
            .is_some_and(|updated| updated.elapsed() < Duration::from_secs(stale_after_seconds))
}

fn default_node_position(
    index: usize,
    cluster: &HaCluster,
    node: &HaNode,
    nodes: &[HaNode],
) -> HaNodePosition {
    let role = node.status.as_ref().map(|status| status.role);
    let rank = cluster
        .connection_ids
        .iter()
        .take(index)
        .filter_map(|id| {
            nodes
                .iter()
                .find(|candidate| &candidate.connection_id == id)
        })
        .filter(|candidate| candidate.status.as_ref().map(|status| status.role) == role)
        .count() as i32;

    match role {
        Some(NodeRole::Primary) => HaNodePosition {
            x: 32,
            y: 32 + rank * HA_NODE_GAP_Y,
        },
        Some(NodeRole::Standby) => HaNodePosition {
            x: 480 + rank * (HA_NODE_CARD_WIDTH as i32 + HA_NODE_GAP_X),
            y: 32,
        },
        None => HaNodePosition {
            x: 32 + index as i32 % 3 * (HA_NODE_CARD_WIDTH as i32 + HA_NODE_GAP_X),
            y: 32 + index as i32 / 3 * HA_NODE_GAP_Y,
        },
    }
}

fn verified_replication_edges(
    cluster: &HaCluster,
    nodes: &[HaNode],
    stale_after_seconds: u64,
) -> Vec<ReplicationEdge> {
    let members: Vec<_> = cluster
        .connection_ids
        .iter()
        .filter_map(|id| nodes.iter().find(|node| &node.connection_id == id))
        .filter(|node| node_is_fresh(node, stale_after_seconds))
        .collect();
    let primaries: Vec<_> = members
        .iter()
        .copied()
        .filter(|node| {
            node.status
                .as_ref()
                .is_some_and(|status| status.role == NodeRole::Primary)
        })
        .collect();
    let standbys: Vec<_> = members
        .iter()
        .copied()
        .filter(|node| {
            node.status
                .as_ref()
                .is_some_and(|status| status.role == NodeRole::Standby)
        })
        .collect();
    let mut edges = Vec::new();

    for standby in standbys {
        let Some(receiver) = standby.status.as_ref().and_then(|status| {
            if let ReplicationStatus::Standby { receiver } = &status.replication {
                receiver.as_ref()
            } else {
                None
            }
        }) else {
            continue;
        };
        let upstream_host = receiver.sender_host.as_deref();
        let upstream_port = receiver
            .sender_port
            .as_deref()
            .and_then(|port| port.parse::<u16>().ok());

        for primary in primaries.iter().filter(|primary| {
            upstream_matches_primary(
                upstream_host,
                upstream_port,
                &primary.configured_host,
                primary.configured_port,
            )
        }) {
            let status = receiver.status.as_deref().unwrap_or("unknown");
            let slot = receiver.slot_name.as_deref().unwrap_or("no slot");
            edges.push(ReplicationEdge {
                from_connection_id: primary.connection_id.clone(),
                to_connection_id: standby.connection_id.clone(),
                label: format!("{status} · {slot}"),
                is_streaming: status.eq_ignore_ascii_case("streaming"),
            });
        }
    }
    edges
}

fn draw_canvas_background(painter: &egui::Painter, rect: egui::Rect, visuals: &egui::Visuals) {
    painter.rect_filled(rect, 6.0, visuals.extreme_bg_color);
    painter.rect_stroke(
        rect,
        6.0,
        egui::Stroke::new(1.0_f32, visuals.widgets.noninteractive.bg_stroke.color),
    );
    let grid_color = visuals.weak_text_color().gamma_multiply(0.18);
    let grid_spacing = 28.0;
    let mut x = rect.left() + grid_spacing;
    while x < rect.right() {
        painter.line_segment(
            [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
            egui::Stroke::new(1.0_f32, grid_color),
        );
        x += grid_spacing;
    }
    let mut y = rect.top() + grid_spacing;
    while y < rect.bottom() {
        painter.line_segment(
            [egui::pos2(rect.left(), y), egui::pos2(rect.right(), y)],
            egui::Stroke::new(1.0_f32, grid_color),
        );
        y += grid_spacing;
    }
}

fn draw_replication_edges(
    painter: &egui::Painter,
    canvas_rect: egui::Rect,
    edges: &[ReplicationEdge],
    positions: &HashMap<String, HaNodePosition>,
) {
    for edge in edges {
        let (Some(from), Some(to)) = (
            positions.get(&edge.from_connection_id),
            positions.get(&edge.to_connection_id),
        ) else {
            continue;
        };
        let from_min = canvas_rect.min + egui::vec2(from.x as f32, from.y as f32);
        let to_min = canvas_rect.min + egui::vec2(to.x as f32, to.y as f32);
        let forward = to_min.x >= from_min.x;
        let start = egui::pos2(
            if forward {
                from_min.x + HA_NODE_CARD_WIDTH
            } else {
                from_min.x
            },
            from_min.y + 30.0,
        );
        let end = egui::pos2(
            if forward {
                to_min.x
            } else {
                to_min.x + HA_NODE_CARD_WIDTH
            },
            to_min.y + 30.0,
        );
        let tangent = ((end.x - start.x).abs() * 0.5).max(56.0) * if forward { 1.0 } else { -1.0 };
        let control_1 = start + egui::vec2(tangent, 0.0);
        let control_2 = end - egui::vec2(tangent, 0.0);
        let color = if edge.is_streaming {
            Color32::from_rgb(100, 220, 130)
        } else {
            Color32::YELLOW
        };
        let stroke = egui::Stroke::new(2.0_f32, color);
        painter.add(egui::epaint::CubicBezierShape::from_points_stroke(
            [start, control_1, control_2, end],
            false,
            Color32::TRANSPARENT,
            stroke,
        ));
        draw_arrow_head(painter, control_2, end, color);

        let midpoint = egui::pos2(
            (start.x + 3.0 * control_1.x + 3.0 * control_2.x + end.x) / 8.0,
            (start.y + 3.0 * control_1.y + 3.0 * control_2.y + end.y) / 8.0 - 10.0,
        );
        painter.text(
            midpoint,
            egui::Align2::CENTER_BOTTOM,
            &edge.label,
            egui::FontId::proportional(11.0),
            color,
        );
    }
}

fn draw_arrow_head(painter: &egui::Painter, start: egui::Pos2, end: egui::Pos2, color: Color32) {
    let dir = (end - start).normalized();
    if !dir.x.is_finite() || !dir.y.is_finite() {
        return;
    }
    let perp = egui::vec2(-dir.y, dir.x);
    let left = end - dir * 10.0 + perp * 5.0;
    let right = end - dir * 10.0 - perp * 5.0;
    painter.add(egui::Shape::convex_polygon(
        vec![end, left, right],
        color,
        egui::Stroke::NONE,
    ));
}

fn primary_standby_details(ui: &mut Ui, standbys: &[PrimaryStandbyStatus], drag: &mut HaNodeDrag) {
    add_draggable_label(
        ui,
        format!("Primary reports {} standby connection(s)", standbys.len()),
        drag,
    );
    for standby in standbys {
        let details = format!(
            "{} / {} — state: {}, sync: {}",
            value_or_unknown(standby.application_name.as_deref()),
            value_or_unknown(standby.client_addr.as_deref()),
            value_or_unknown(standby.state.as_deref()),
            value_or_unknown(standby.sync_state.as_deref())
        );
        add_draggable_label_widget(ui, egui::Label::new(details.clone()).truncate(), drag)
            .on_hover_text(details);
        detail_row(ui, "Sent LSN", standby.sent_lsn.as_deref(), drag);
        detail_row(ui, "Written LSN", standby.write_lsn.as_deref(), drag);
        detail_row(ui, "Flushed LSN", standby.flush_lsn.as_deref(), drag);
        detail_row(ui, "Replayed LSN", standby.replay_lsn.as_deref(), drag);
        let write_lag = format_lag(standby.write_lag_seconds);
        let flush_lag = format_lag(standby.flush_lag_seconds);
        let replay_lag = format_lag(standby.replay_lag_seconds);
        detail_row(ui, "Write lag", write_lag.as_deref(), drag);
        detail_row(ui, "Flush lag", flush_lag.as_deref(), drag);
        detail_row(ui, "Replay lag", replay_lag.as_deref(), drag);
    }
}

fn wal_receiver_details(ui: &mut Ui, receiver: &WalReceiverStatus, drag: &mut HaNodeDrag) {
    let status = format!(
        "WAL receiver: {}",
        value_or_unknown(receiver.status.as_deref())
    );
    add_draggable_label_widget(ui, egui::Label::new(status.clone()).truncate(), drag)
        .on_hover_text(status);
    detail_row(ui, "Sender", receiver.sender_host.as_deref(), drag);
    detail_row(ui, "Sender port", receiver.sender_port.as_deref(), drag);
    detail_row(ui, "Replication slot", receiver.slot_name.as_deref(), drag);
    detail_row(
        ui,
        "Latest received LSN",
        receiver.latest_end_lsn.as_deref(),
        drag,
    );
    detail_row(
        ui,
        "Latest received at",
        receiver.latest_end_time.as_deref(),
        drag,
    );
    detail_row(ui, "Replayed LSN", receiver.replay_lsn.as_deref(), drag);
    detail_row(
        ui,
        "Last replayed transaction",
        receiver.last_replay_at.as_deref(),
        drag,
    );
}

fn detail_row(ui: &mut Ui, label: &str, value: Option<&str>, drag: &mut HaNodeDrag) {
    let value = value_or_unknown(value);
    ui.horizontal(|ui| {
        add_draggable_label(ui, RichText::new(label).small().color(Color32::GRAY), drag);
        add_draggable_label_widget(ui, egui::Label::new(value).truncate(), drag)
            .on_hover_text(value);
    });
}

fn value_or_unknown(value: Option<&str>) -> &str {
    value.filter(|value| !value.is_empty()).unwrap_or("Unknown")
}

fn format_lag(seconds: Option<f64>) -> Option<String> {
    seconds.map(|seconds| format!("{seconds:.3} s"))
}

fn upstream_matches_primary(
    upstream_host: Option<&str>,
    upstream_port: Option<u16>,
    primary_host: &str,
    primary_port: u16,
) -> bool {
    upstream_host.is_some_and(|host| {
        host.trim().eq_ignore_ascii_case(primary_host.trim()) && upstream_port == Some(primary_port)
    })
}

#[cfg(test)]
mod tests {
    use super::{
        HA_NODE_CARD_HEIGHT, HA_NODE_CARD_WIDTH, HaNodeTab, default_node_position,
        render_ha_overview, render_node, upstream_matches_primary, verified_replication_edges,
    };
    use crate::ha::{
        HaCluster, HaMonitoringConfig, HaNode, HaNodeStatus, NodeRole, PrimaryStandbyStatus,
        ReplicationStatus, WalReceiverStatus,
    };
    use crate::models::ConnectionConfig;
    use std::collections::{HashMap, VecDeque};
    use std::time::Instant;

    #[test]
    fn topology_requires_upstream_metadata_to_match_profile_endpoint() {
        assert!(upstream_matches_primary(
            Some("db-primary.internal"),
            Some(5432),
            "DB-PRIMARY.INTERNAL",
            5432
        ));
        assert!(!upstream_matches_primary(
            Some("db-primary.internal"),
            Some(5432),
            "10.0.0.12",
            5432
        ));
        assert!(!upstream_matches_primary(
            Some("db-primary.internal"),
            Some(5433),
            "db-primary.internal",
            5432
        ));
        assert!(!upstream_matches_primary(
            None,
            Some(5432),
            "db-primary.internal",
            5432
        ));
    }

    #[test]
    fn default_graph_positions_put_standbys_to_the_right_of_primary() {
        let cluster = HaCluster {
            id: "cluster-1".to_string(),
            name: "Cluster 1".to_string(),
            connection_ids: vec![
                "primary".to_string(),
                "standby-1".to_string(),
                "standby-2".to_string(),
            ],
            node_positions: HashMap::new(),
        };
        let nodes = vec![
            node_with_role("primary", "server-01", 5432, NodeRole::Primary),
            node_with_role("standby-1", "server-02", 5432, NodeRole::Standby),
            node_with_role("standby-2", "server-03", 5432, NodeRole::Standby),
        ];
        let primary = default_node_position(0, &cluster, &nodes[0], &nodes);
        let standby_1 = default_node_position(1, &cluster, &nodes[1], &nodes);
        let standby_2 = default_node_position(2, &cluster, &nodes[2], &nodes);

        assert!(primary.x < standby_1.x);
        assert!(standby_1.x < standby_2.x);
        assert_eq!(primary.y, standby_1.y);
        assert_eq!(standby_1.y, standby_2.y);
    }

    #[test]
    fn graph_edges_require_fresh_reported_upstream_to_match_primary_profile() {
        let cluster = HaCluster {
            id: "cluster-1".to_string(),
            name: "Cluster 1".to_string(),
            connection_ids: vec!["primary".to_string(), "standby".to_string()],
            node_positions: HashMap::new(),
        };
        let mut primary = node_with_role("primary", "server-01", 5432, NodeRole::Primary);
        let mut standby = node_with_role("standby", "server-02", 5432, NodeRole::Standby);
        standby.status = Some(HaNodeStatus {
            role: NodeRole::Standby,
            replication: ReplicationStatus::Standby {
                receiver: Some(streaming_receiver("server-01")),
            },
            system_identifier: None,
            system_identifier_error: None,
        });
        let nodes = vec![primary.clone(), standby.clone()];

        let edges = verified_replication_edges(&cluster, &nodes, 45);
        assert_eq!(edges.len(), 1);
        assert!(edges[0].is_streaming);

        primary.configured_host = "different-host".to_string();
        let nodes = vec![primary, standby.clone()];
        assert!(verified_replication_edges(&cluster, &nodes, 45).is_empty());

        standby.last_updated = Some(Instant::now() - std::time::Duration::from_secs(60));
        let nodes = vec![
            node_with_role("primary", "server-01", 5432, NodeRole::Primary),
            standby,
        ];
        assert!(verified_replication_edges(&cluster, &nodes, 45).is_empty());
    }

    #[test]
    fn graph_card_wraps_long_replication_details_to_its_slot_width() {
        let mut primary = node_with_role("primary", "server-01", 5432, NodeRole::Primary);
        primary.status.as_mut().unwrap().replication = ReplicationStatus::Primary {
            standbys: vec![PrimaryStandbyStatus {
                application_name: Some("replica-east-region-cluster-identifier-01".to_string()),
                client_addr: Some("2001:0db8:85a3:0000:0000:8a2e:0370:7334".to_string()),
                state: Some("streaming".to_string()),
                sync_state: Some("async".to_string()),
                sent_lsn: None,
                write_lsn: None,
                flush_lsn: None,
                replay_lsn: None,
                write_lag_seconds: None,
                flush_lag_seconds: None,
                replay_lag_seconds: None,
            }],
        };
        let connection = ConnectionConfig {
            id: primary.connection_id.clone(),
            name: primary.name.clone(),
            host: primary.configured_host.clone(),
            ..ConnectionConfig::default()
        };
        let context = egui::Context::default();
        let mut rendered_width = 0.0;
        let _ = context.run(Default::default(), |context| {
            egui::CentralPanel::default().show(context, |ui| {
                let card_rect = egui::Rect::from_min_size(
                    ui.max_rect().min,
                    egui::vec2(HA_NODE_CARD_WIDTH, HA_NODE_CARD_HEIGHT),
                );
                let response = ui.allocate_new_ui(
                    egui::UiBuilder::new()
                        .max_rect(card_rect)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                    |node_ui| {
                        let mut tab = HaNodeTab::Status;
                        let mut drafts = HashMap::new();
                        render_node(
                            node_ui,
                            &primary,
                            &connection,
                            45,
                            &mut tab,
                            &mut drafts,
                            "cluster-1",
                            "Cluster 1",
                            false,
                        );
                        node_ui.min_rect().width()
                    },
                );
                rendered_width = response.inner;
            });
        });

        assert!(
            rendered_width <= HA_NODE_CARD_WIDTH + 1.0,
            "card expanded to {rendered_width} points"
        );
    }

    #[test]
    fn graph_body_receives_pointer_drag_without_blocking_tabs() {
        let node = node_with_role("primary", "server-01", 5432, NodeRole::Primary);
        let connection = ConnectionConfig {
            id: node.connection_id.clone(),
            name: node.name.clone(),
            host: node.configured_host.clone(),
            ..ConnectionConfig::default()
        };
        let context = egui::Context::default();
        let mut tab = HaNodeTab::Status;
        let mut drafts = HashMap::new();
        let screen_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 800.0));
        let input = |events| egui::RawInput {
            screen_rect: Some(screen_rect),
            events,
            ..Default::default()
        };

        let (output, _) = render_node_frame(
            &context,
            input(Vec::new()),
            &node,
            &connection,
            &mut tab,
            &mut drafts,
        );
        let body_text_center = rendered_text_center(&output, "Endpoint: server-01:5432 / postgres")
            .expect("node body text should be rendered");
        let title_center =
            rendered_text_center(&output, "primary").expect("node title should be rendered");
        let connection_tab_center =
            rendered_text_center(&output, "Connection").expect("Connection tab should be rendered");
        let moved_to = body_text_center + egui::vec2(40.0, 0.0);
        let title_moved_to = title_center + egui::vec2(0.0, 40.0);

        let _ = render_node_frame(
            &context,
            input(vec![
                egui::Event::PointerMoved(body_text_center),
                egui::Event::PointerButton {
                    pos: body_text_center,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::default(),
                },
            ]),
            &node,
            &connection,
            &mut tab,
            &mut drafts,
        );
        let (_, drag_delta) = render_node_frame(
            &context,
            input(vec![egui::Event::PointerMoved(moved_to)]),
            &node,
            &connection,
            &mut tab,
            &mut drafts,
        );
        assert!(drag_delta.x > 0.0, "drag delta was {drag_delta:?}");

        let _ = render_node_frame(
            &context,
            input(vec![
                egui::Event::PointerMoved(moved_to),
                egui::Event::PointerButton {
                    pos: moved_to,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::default(),
                },
            ]),
            &node,
            &connection,
            &mut tab,
            &mut drafts,
        );
        let _ = render_node_frame(
            &context,
            input(vec![
                egui::Event::PointerMoved(title_center),
                egui::Event::PointerButton {
                    pos: title_center,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::default(),
                },
            ]),
            &node,
            &connection,
            &mut tab,
            &mut drafts,
        );
        let (_, title_drag_delta) = render_node_frame(
            &context,
            input(vec![egui::Event::PointerMoved(title_moved_to)]),
            &node,
            &connection,
            &mut tab,
            &mut drafts,
        );
        assert!(
            title_drag_delta.y > 0.0,
            "title drag delta was {title_drag_delta:?}"
        );
        let _ = render_node_frame(
            &context,
            input(vec![
                egui::Event::PointerMoved(title_moved_to),
                egui::Event::PointerButton {
                    pos: title_moved_to,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::default(),
                },
            ]),
            &node,
            &connection,
            &mut tab,
            &mut drafts,
        );
        let _ = render_node_frame(
            &context,
            input(vec![
                egui::Event::PointerMoved(connection_tab_center),
                egui::Event::PointerButton {
                    pos: connection_tab_center,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::default(),
                },
            ]),
            &node,
            &connection,
            &mut tab,
            &mut drafts,
        );
        let _ = render_node_frame(
            &context,
            input(vec![egui::Event::PointerButton {
                pos: connection_tab_center,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::default(),
            }]),
            &node,
            &connection,
            &mut tab,
            &mut drafts,
        );
        assert!(tab == HaNodeTab::Connection);
    }

    #[test]
    fn graph_nodes_render_inside_their_canvas_slots() {
        let primary_connection = ConnectionConfig {
            id: "server-1".to_string(),
            name: "Primary".to_string(),
            host: "server-01".to_string(),
            ..ConnectionConfig::default()
        };
        let standby_connection = ConnectionConfig {
            id: "server-2".to_string(),
            name: "Standby".to_string(),
            host: "server-02".to_string(),
            ..ConnectionConfig::default()
        };
        let saved_connections = vec![primary_connection.clone(), standby_connection.clone()];
        let mut clusters = vec![HaCluster {
            id: "cluster-1".to_string(),
            name: "Cluster 1".to_string(),
            connection_ids: vec![primary_connection.id.clone(), standby_connection.id.clone()],
            node_positions: HashMap::new(),
        }];
        let mut standby = node_with_role("server-2", "server-02", 5432, NodeRole::Standby);
        standby.status = Some(HaNodeStatus {
            role: NodeRole::Standby,
            replication: ReplicationStatus::Standby {
                receiver: Some(streaming_receiver("server-01")),
            },
            system_identifier: Some("1".to_string()),
            system_identifier_error: None,
        });
        let nodes = vec![
            node_with_role("server-1", "server-01", 5432, NodeRole::Primary),
            standby,
        ];
        let mut monitoring = HaMonitoringConfig::default();
        let mut new_cluster_name = String::new();
        let mut selected_connection = None;
        let mut node_tabs = HashMap::<String, HaNodeTab>::new();
        let mut node_config_drafts = HashMap::new();
        let events = VecDeque::new();

        let context = egui::Context::default();
        let _ = context.run(Default::default(), |context| {
            egui::CentralPanel::default().show(context, |ui| {
                render_ha_overview(
                    ui,
                    &mut clusters,
                    &saved_connections,
                    &nodes,
                    false,
                    &mut monitoring,
                    &events,
                    &mut new_cluster_name,
                    &mut selected_connection,
                    &mut node_tabs,
                    &mut node_config_drafts,
                );
            });
        });
    }

    fn node_with_role(id: &str, host: &str, port: u16, role: NodeRole) -> HaNode {
        let replication = match role {
            NodeRole::Primary => ReplicationStatus::Primary {
                standbys: Vec::new(),
            },
            NodeRole::Standby => ReplicationStatus::Standby { receiver: None },
        };
        HaNode {
            connection_id: id.to_string(),
            name: id.to_string(),
            host_port: format!("{host}:{port}"),
            database: "postgres".to_string(),
            configured_host: host.to_string(),
            configured_port: port,
            status: Some(HaNodeStatus {
                role,
                replication,
                system_identifier: Some("1".to_string()),
                system_identifier_error: None,
            }),
            error: None,
            last_updated: Some(Instant::now()),
            is_refreshing: false,
            is_connected: true,
        }
    }

    fn streaming_receiver(sender_host: &str) -> WalReceiverStatus {
        WalReceiverStatus {
            status: Some("streaming".to_string()),
            sender_host: Some(sender_host.to_string()),
            sender_port: Some("5432".to_string()),
            slot_name: Some("standby_slot".to_string()),
            receive_start_lsn: None,
            written_lsn: None,
            flushed_lsn: None,
            latest_end_lsn: None,
            latest_end_time: None,
            replay_lsn: None,
            last_replay_at: None,
        }
    }

    fn render_node_frame(
        context: &egui::Context,
        input: egui::RawInput,
        node: &HaNode,
        connection: &ConnectionConfig,
        tab: &mut HaNodeTab,
        drafts: &mut HashMap<String, ConnectionConfig>,
    ) -> (egui::FullOutput, egui::Vec2) {
        let mut drag_delta = egui::Vec2::ZERO;
        let output = context.run(input, |context| {
            egui::CentralPanel::default().show(context, |ui| {
                let card_rect = egui::Rect::from_min_size(
                    ui.max_rect().min,
                    egui::vec2(HA_NODE_CARD_WIDTH, HA_NODE_CARD_HEIGHT),
                );
                let response = ui.allocate_new_ui(
                    egui::UiBuilder::new()
                        .max_rect(card_rect)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                    |node_ui| {
                        render_node(
                            node_ui,
                            node,
                            connection,
                            45,
                            tab,
                            drafts,
                            "cluster-1",
                            "Cluster 1",
                            false,
                        )
                    },
                );
                drag_delta = response.inner.1;
            });
        });
        (output, drag_delta)
    }

    fn rendered_text_center(output: &egui::FullOutput, text: &str) -> Option<egui::Pos2> {
        output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Text(text_shape) if text_shape.galley.text() == text => {
                    Some(text_shape.pos + text_shape.galley.size() * 0.5)
                }
                _ => None,
            })
    }
}
