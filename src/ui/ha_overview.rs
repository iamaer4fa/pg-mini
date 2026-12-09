use crate::ha::{
    HaCluster, HaEventSeverity, HaMonitoringConfig, HaNode, HaStatusChange, NodeRole,
    PrimaryStandbyStatus, ReplicationStatus, WalReceiverStatus,
};
use crate::ha::{TopologyNode, TopologyNodeState};
use crate::models::ConnectionConfig;
use egui::{Color32, RichText, Ui};
use std::collections::HashMap;
use std::time::Duration;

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
) -> (bool, bool, Option<HaOverviewAction>) {
    let mut refresh = false;
    let mut config_changed = false;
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
                    let card_spacing = ui.spacing().item_spacing.x;
                    let available_width = ui.available_width();
                    let card_width = if available_width >= 560.0 {
                        ((available_width - card_spacing) / 2.0).min(360.0)
                    } else {
                        available_width
                    };
                    ui.horizontal_wrapped(|ui| {
                        for connection_id in &cluster.connection_ids {
                            if let Some(node) = nodes
                                .iter()
                                .find(|node| &node.connection_id == connection_id)
                            {
                                let Some(connection) = saved_connections
                                    .iter()
                                    .find(|connection| &connection.id == connection_id)
                                else {
                                    continue;
                                };
                                let cluster_nodes: Vec<_> = cluster
                                    .connection_ids
                                    .iter()
                                    .filter_map(|id| {
                                        nodes.iter().find(|node| &node.connection_id == id)
                                    })
                                    .collect();
                                let other_primary_is_online = cluster_nodes.iter().any(|other| {
                                    other.connection_id != node.connection_id
                                        && other.is_connected
                                        && other.error.is_none()
                                        && other.last_updated.is_some_and(|updated| {
                                            updated.elapsed()
                                                < Duration::from_secs(
                                                    monitoring.stale_after_seconds,
                                                )
                                        })
                                        && other
                                            .status
                                            .as_ref()
                                            .is_some_and(|status| status.role == NodeRole::Primary)
                                });
                                let response = ui.allocate_ui_with_layout(
                                    egui::vec2(card_width, 0.0),
                                    egui::Layout::top_down(egui::Align::Min),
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
                                if response.inner.is_some() {
                                    action = response.inner;
                                }
                            }
                        }
                    });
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

                    render_relationships(ui, cluster, nodes, monitoring.stale_after_seconds);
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
    (refresh, config_changed, action)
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
) -> Option<HaOverviewAction> {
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

    ui.group(|ui| {
        let id = ui.make_persistent_id(("ha_node", &node.connection_id));
        let header =
            egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, true)
                .show_header(ui, |ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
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
                    ui.label(RichText::new(&node.name).strong());
                    ui.label(RichText::new(format!("{role} · {connection_state}")).small());
                });
        header.body(|ui| {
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
                    );
                }
                HaNodeTab::Connection => {
                    if let Some(edit_action) = render_connection_settings(ui, connection, drafts) {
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
    });

    if discard_draft {
        drafts.remove(&node.connection_id);
    }
    action
}

fn render_node_status(
    ui: &mut Ui,
    node: &HaNode,
    stale_after_seconds: u64,
    cluster_id: &str,
    cluster_name: &str,
    other_primary_is_online: bool,
    action: &mut Option<HaOverviewAction>,
) {
    ui.label(format!("Endpoint: {} / {}", node.host_port, node.database));
    ui.horizontal(|ui| {
        if let Some(updated) = node.last_updated {
            let age = updated.elapsed();
            if age >= Duration::from_secs(stale_after_seconds) {
                ui.label(
                    RichText::new(format!("STALE — updated {}s ago", age.as_secs()))
                        .small()
                        .color(Color32::YELLOW),
                );
            } else {
                ui.label(
                    RichText::new(format!("Updated {}s ago", age.as_secs()))
                        .small()
                        .color(Color32::GRAY),
                );
            }
        } else if node.is_refreshing {
            ui.label(RichText::new("Checking...").small().color(Color32::YELLOW));
        } else {
            ui.label(RichText::new("Not checked").small().color(Color32::GRAY));
        }
        if node.is_connected && node.error.is_none() {
            ui.label(RichText::new("Connected").color(Color32::LIGHT_GREEN));
        } else if node.is_connected {
            ui.label(RichText::new("Status check failed").color(Color32::YELLOW));
        } else {
            ui.label(RichText::new("Not connected").color(Color32::GRAY));
        }
    });
    if let Some(error) = &node.error {
        ui.label(RichText::new(error).color(Color32::YELLOW));
    }
    match &node.status {
        Some(status) => {
            let role_color = match status.role {
                NodeRole::Primary => Color32::from_rgb(100, 220, 130),
                NodeRole::Standby => Color32::from_rgb(100, 180, 255),
            };
            ui.label(
                RichText::new(status.role.label())
                    .color(role_color)
                    .strong(),
            );
            if let Some(identifier) = &status.system_identifier {
                ui.label(format!("Cluster system identifier: {identifier}"));
            } else if let Some(error) = &status.system_identifier_error {
                ui.label(
                    RichText::new(format!("Cluster identifier unknown: {error}"))
                        .small()
                        .color(Color32::YELLOW),
                );
            }
            match &status.replication {
                ReplicationStatus::Primary { standbys } => {
                    primary_standby_details(ui, standbys);
                }
                ReplicationStatus::Standby { receiver } => {
                    if let Some(receiver) = receiver {
                        wal_receiver_details(ui, receiver);
                    } else {
                        ui.label("WAL receiver: none reported");
                    }
                }
                ReplicationStatus::Unknown { reason } => {
                    ui.label(
                        RichText::new(format!("Replication status unknown: {reason}"))
                            .color(Color32::YELLOW),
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
                    ui.label(
                        RichText::new("Promotion is disabled while another primary is reachable.")
                            .small()
                            .color(Color32::YELLOW),
                    );
                }
            } else {
                ui.label(
                    RichText::new(
                        "A primary cannot be demoted through PostgreSQL SQL alone; server reconfiguration is required.",
                    )
                    .small()
                    .color(Color32::GRAY),
                );
            }
        }
        None if node.is_connected => {
            ui.label(RichText::new("Role unknown").color(Color32::YELLOW));
        }
        None => {
            ui.label(RichText::new("Role unknown").color(Color32::GRAY));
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
) -> Option<ProfileEditAction> {
    let draft = drafts
        .entry(connection.id.clone())
        .or_insert_with(|| connection.clone());
    ui.label(
        RichText::new(
            "Changes apply to the saved PostgreSQL profile; reconnect to use updated connection settings.",
        )
        .small()
        .color(Color32::GRAY),
    );
    ui.label(
        RichText::new(
            "These are PostgreSQL credentials, not OS sudo credentials. The password is saved with this profile.",
        )
        .small()
        .color(Color32::GRAY),
    );
    egui::Grid::new(("ha_node_connection", &connection.id))
        .num_columns(2)
        .spacing([10.0, 6.0])
        .show(ui, |ui| {
            ui.label("Profile name");
            ui.text_edit_singleline(&mut draft.name);
            ui.end_row();

            ui.label("Host");
            ui.text_edit_singleline(&mut draft.host);
            ui.end_row();

            ui.label("Port");
            ui.add(egui::DragValue::new(&mut draft.port).range(1..=u16::MAX));
            ui.end_row();

            ui.label("Database");
            ui.text_edit_singleline(&mut draft.database);
            ui.end_row();

            ui.label("Username");
            ui.text_edit_singleline(&mut draft.username);
            ui.end_row();

            ui.label("Password");
            ui.add(egui::TextEdit::singleline(&mut draft.password).password(true));
            ui.end_row();

            ui.label("TLS");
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
                ui.label("CA certificate path");
                ui.text_edit_singleline(&mut draft.tls_root_cert);
                ui.end_row();
            }

            ui.label("Statement timeout");
            ui.add(
                egui::DragValue::new(&mut draft.statement_timeout_seconds)
                    .range(0..=86_400)
                    .suffix(" s"),
            );
            ui.end_row();

            ui.label("Lock timeout");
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

fn render_relationships(
    ui: &mut Ui,
    cluster: &HaCluster,
    nodes: &[HaNode],
    stale_after_seconds: u64,
) {
    ui.label(RichText::new("Topology").strong());
    let configured_members: Vec<_> = cluster
        .connection_ids
        .iter()
        .filter_map(|id| nodes.iter().find(|node| &node.connection_id == id))
        .collect();
    let members: Vec<_> = configured_members
        .iter()
        .copied()
        .filter(|node| {
            node.is_connected
                && node.error.is_none()
                && node.last_updated.is_some_and(|updated| {
                    updated.elapsed() < Duration::from_secs(stale_after_seconds)
                })
        })
        .collect();
    let primaries: Vec<_> = members
        .iter()
        .copied()
        .filter(|node| {
            node.status
                .as_ref()
                .is_some_and(|s| s.role == NodeRole::Primary)
        })
        .collect();
    let standbys: Vec<_> = members
        .iter()
        .copied()
        .filter(|node| {
            node.status
                .as_ref()
                .is_some_and(|s| s.role == NodeRole::Standby)
        })
        .collect();

    // 1. Allocate the canvas once primaries and standbys are known
    let rows = primaries.len().max(standbys.len()).max(1) as f32;
    let box_size = egui::vec2(190.0, 56.0);
    let height = (rows * 68.0 + 24.0).max(140.0);
    let desired_size = egui::vec2(ui.available_width().max(240.0), height);
    let (rect, _response) = ui.allocate_exact_size(desired_size, egui::Sense::hover());
    let painter = ui.painter_at(rect);
    let visuals = ui.visuals().clone();

    painter.rect_filled(rect, 6.0, visuals.panel_fill);

    painter.rect_stroke(
        rect,
        6.0,
        egui::Stroke::new(1.0_f32, visuals.widgets.noninteractive.bg_stroke.color),
    );

    let left_x = rect.left() + 16.0;
    let right_x = (rect.right() - box_size.x - 16.0).max(left_x);

    let mut primary_rects: HashMap<String, egui::Rect> = HashMap::new();
    let mut standby_rects: HashMap<String, egui::Rect> = HashMap::new();

    for (idx, primary) in primaries.iter().enumerate() {
        let node_rect = egui::Rect::from_min_size(
            egui::pos2(left_x, rect.top() + 14.0 + idx as f32 * 68.0),
            box_size,
        );
        primary_rects.insert(primary.connection_id.clone(), node_rect);
        let topo_node = TopologyNode {
            connection_id: primary.connection_id.clone(),
            label: primary.name.clone(),
            endpoint: primary.host_port.clone(),
            role_label: "Primary".to_string(),
            state: TopologyNodeState::PrimaryHealthy,
            system_identifier: primary
                .status
                .as_ref()
                .and_then(|s| s.system_identifier.clone()),
        };
        draw_node_box(&painter, node_rect, &topo_node, false, &visuals);
    }

    for (idx, standby) in standbys.iter().enumerate() {
        let node_rect = egui::Rect::from_min_size(
            egui::pos2(right_x, rect.top() + 14.0 + idx as f32 * 68.0),
            box_size,
        );
        standby_rects.insert(standby.connection_id.clone(), node_rect);
        let topo_node = TopologyNode {
            connection_id: standby.connection_id.clone(),
            label: standby.name.clone(),
            endpoint: standby.host_port.clone(),
            role_label: "Standby".to_string(),
            state: TopologyNodeState::StandbyHealthy,
            system_identifier: standby
                .status
                .as_ref()
                .and_then(|s| s.system_identifier.clone()),
        };
        draw_node_box(&painter, node_rect, &topo_node, false, &visuals);
    }

    for standby in &standbys {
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
            if let (Some(&from_rect), Some(&to_rect)) = (
                primary_rects.get(&primary.connection_id),
                standby_rects.get(&standby.connection_id),
            ) {
                let start = from_rect.right_center();
                let end = to_rect.left_center();
                let stroke = egui::Stroke::new(2.0_f32, Color32::from_rgb(100, 220, 130));
                painter.line_segment([start, end], stroke);
                draw_arrow_head(&painter, start, end, stroke.color);

                let midpoint = egui::pos2((start.x + end.x) * 0.5, (start.y + end.y) * 0.5 - 10.0);
                let edge_label = format!(
                    "{} · {}",
                    receiver.status.as_deref().unwrap_or("unknown"),
                    receiver.slot_name.as_deref().unwrap_or("no slot"),
                );
                painter.text(
                    midpoint,
                    egui::Align2::CENTER_BOTTOM,
                    edge_label,
                    egui::FontId::proportional(11.0),
                    visuals.strong_text_color(),
                );
            }
        }
    }
}

fn primary_standby_details(ui: &mut Ui, standbys: &[PrimaryStandbyStatus]) {
    ui.label(format!(
        "Primary reports {} standby connection(s)",
        standbys.len()
    ));
    for standby in standbys {
        ui.label(format!(
            "{} / {} — state: {}, sync: {}",
            value_or_unknown(standby.application_name.as_deref()),
            value_or_unknown(standby.client_addr.as_deref()),
            value_or_unknown(standby.state.as_deref()),
            value_or_unknown(standby.sync_state.as_deref())
        ));
        detail_row(ui, "Sent LSN", standby.sent_lsn.as_deref());
        detail_row(ui, "Written LSN", standby.write_lsn.as_deref());
        detail_row(ui, "Flushed LSN", standby.flush_lsn.as_deref());
        detail_row(ui, "Replayed LSN", standby.replay_lsn.as_deref());
        let write_lag = format_lag(standby.write_lag_seconds);
        let flush_lag = format_lag(standby.flush_lag_seconds);
        let replay_lag = format_lag(standby.replay_lag_seconds);
        detail_row(ui, "Write lag", write_lag.as_deref());
        detail_row(ui, "Flush lag", flush_lag.as_deref());
        detail_row(ui, "Replay lag", replay_lag.as_deref());
    }
}

fn wal_receiver_details(ui: &mut Ui, receiver: &WalReceiverStatus) {
    ui.label(format!(
        "WAL receiver: {}",
        value_or_unknown(receiver.status.as_deref())
    ));
    detail_row(ui, "Sender", receiver.sender_host.as_deref());
    detail_row(ui, "Sender port", receiver.sender_port.as_deref());
    detail_row(ui, "Replication slot", receiver.slot_name.as_deref());
    detail_row(
        ui,
        "Latest received LSN",
        receiver.latest_end_lsn.as_deref(),
    );
    detail_row(
        ui,
        "Latest received at",
        receiver.latest_end_time.as_deref(),
    );
    detail_row(ui, "Replayed LSN", receiver.replay_lsn.as_deref());
    detail_row(
        ui,
        "Last replayed transaction",
        receiver.last_replay_at.as_deref(),
    );
}

fn detail_row(ui: &mut Ui, label: &str, value: Option<&str>) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).small().color(Color32::GRAY));
        ui.label(value_or_unknown(value));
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

fn draw_node_box(
    painter: &egui::Painter,
    rect: egui::Rect,
    node: &TopologyNode,
    is_selected: bool,
    visuals: &egui::Visuals,
) {
    let accent = match node.state {
        TopologyNodeState::PrimaryHealthy => Color32::from_rgb(100, 220, 130),
        TopologyNodeState::StandbyHealthy => Color32::from_rgb(100, 180, 255),
        TopologyNodeState::Stale => Color32::YELLOW,
        TopologyNodeState::Error => Color32::LIGHT_RED,
        TopologyNodeState::Disconnected => visuals.weak_text_color(),
    };
    let stroke_width: f32 = if is_selected { 2.5 } else { 1.25 };

    painter.rect_filled(rect, 6.0, visuals.extreme_bg_color);
    painter.rect_stroke(rect, 6.0, egui::Stroke::new(stroke_width, accent));
    painter.text(
        rect.left_top() + egui::vec2(10.0, 8.0),
        egui::Align2::LEFT_TOP,
        &node.label,
        egui::FontId::proportional(14.0),
        visuals.text_color(),
    );
    painter.text(
        rect.right_top() + egui::vec2(-10.0, 9.0),
        egui::Align2::RIGHT_TOP,
        &node.role_label,
        egui::FontId::proportional(12.0),
        accent,
    );
    painter.text(
        rect.left_top() + egui::vec2(10.0, 28.0),
        egui::Align2::LEFT_TOP,
        &node.endpoint,
        egui::FontId::proportional(11.5),
        visuals.weak_text_color(),
    );
}

fn draw_arrow_head(painter: &egui::Painter, start: egui::Pos2, end: egui::Pos2, color: Color32) {
    let dir = (end - start).normalized();
    if !dir.x.is_finite() || !dir.y.is_finite() {
        return;
    }
    let perp = egui::vec2(-dir.y, dir.x);
    let tip = end;
    let left = tip - dir * 10.0 + perp * 5.0;
    let right = tip - dir * 10.0 - perp * 5.0;
    painter.add(egui::Shape::convex_polygon(
        vec![tip, left, right],
        color,
        egui::Stroke::NONE,
    ));
}

#[cfg(test)]
mod tests {
    use super::{HaNodeTab, render_ha_overview, upstream_matches_primary};
    use crate::ha::{HaCluster, HaMonitoringConfig, HaNode};
    use crate::models::ConnectionConfig;
    use std::collections::{HashMap, VecDeque};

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
    fn wrapped_node_card_renders_inside_a_vertical_child_layout() {
        let connection = ConnectionConfig {
            id: "server-1".to_string(),
            name: "Server 1".to_string(),
            ..ConnectionConfig::default()
        };
        let saved_connections = vec![connection.clone()];
        let mut clusters = vec![HaCluster {
            id: "cluster-1".to_string(),
            name: "Cluster 1".to_string(),
            connection_ids: vec![connection.id.clone()],
        }];
        let nodes = vec![HaNode {
            connection_id: connection.id.clone(),
            name: connection.name.clone(),
            host_port: "localhost:5432".to_string(),
            database: "postgres".to_string(),
            configured_host: connection.host.clone(),
            configured_port: connection.port,
            status: None,
            error: None,
            last_updated: None,
            is_refreshing: false,
            is_connected: false,
        }];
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
}
