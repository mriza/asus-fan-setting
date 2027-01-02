//! `com.canonical.dbusmenu` interface and layout builder for the system tray menu.

use std::collections::HashMap;
use std::sync::{mpsc, Arc, Mutex};

use zbus::interface;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedValue, Value};

use crate::tray::TraySharedState;
use crate::tray_model::{TrayCommand, TrayMenuEntry};

pub(crate) const MENU_OBJECT_PATH: &str = "/MenuBar";

type MenuProps = HashMap<String, OwnedValue>;
type MenuLayoutNode = (i32, MenuProps, Vec<OwnedValue>);
type MenuEventTuple = (i32, String, OwnedValue, u32);

pub(crate) struct DBusMenuIface {
    pub(crate) shared: Arc<Mutex<TraySharedState>>,
    pub(crate) icon_theme_path: Vec<String>,
    pub(crate) cmd_tx: mpsc::Sender<TrayCommand>,
}

impl DBusMenuIface {
    fn handle_event(&self, id: i32, event_id: &str) {
        if event_id != "clicked" {
            return;
        }
        let command = {
            let guard = self.shared.lock().unwrap_or_else(|err| err.into_inner());
            guard.menu_items.iter().find_map(|entry| match entry {
                TrayMenuEntry::Action {
                    id: entry_id,
                    enabled: true,
                    command,
                    ..
                } if *entry_id == id => Some(command.clone()),
                _ => None,
            })
        };
        if let Some(cmd) = command {
            let _ = self.cmd_tx.send(cmd);
        }
    }
}

#[interface(name = "com.canonical.dbusmenu")]
impl DBusMenuIface {
    #[zbus(property, name = "Version")]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property, name = "TextDirection")]
    fn text_direction(&self) -> String {
        "ltr".to_string()
    }

    #[zbus(property, name = "Status")]
    fn status(&self) -> String {
        "normal".to_string()
    }

    #[zbus(property, name = "IconThemePath")]
    fn icon_theme_path(&self) -> Vec<String> {
        self.icon_theme_path.clone()
    }

    #[zbus(name = "GetLayout", out_args("revision", "layout"))]
    fn get_layout(
        &self,
        parent_id: i32,
        recursion_depth: i32,
        property_names: Vec<String>,
    ) -> (u32, MenuLayoutNode) {
        let guard = self.shared.lock().unwrap_or_else(|err| err.into_inner());
        let node = build_menu_layout_node(
            &guard.menu_items,
            parent_id,
            recursion_depth,
            &property_names,
        );
        (guard.revision, node)
    }

    #[zbus(name = "GetGroupProperties")]
    fn get_group_properties(
        &self,
        ids: Vec<i32>,
        property_names: Vec<String>,
    ) -> Vec<(i32, MenuProps)> {
        let guard = self.shared.lock().unwrap_or_else(|err| err.into_inner());
        let include_all = ids.is_empty();
        let mut out = Vec::new();
        if include_all || ids.contains(&0) {
            out.push((0, filter_props(root_menu_props(), &property_names)));
        }
        for entry in &guard.menu_items {
            let entry_id = menu_entry_id(entry);
            if include_all || ids.contains(&entry_id) {
                out.push((entry_id, dbusmenu_entry_props(entry, &property_names)));
            }
        }
        out
    }

    #[zbus(name = "GetProperty")]
    fn get_property(&self, id: i32, name: String) -> zbus::fdo::Result<OwnedValue> {
        let guard = self.shared.lock().unwrap_or_else(|err| err.into_inner());
        let props = if id == 0 {
            root_menu_props()
        } else if let Some(entry) = guard.menu_items.iter().find(|e| menu_entry_id(e) == id) {
            dbusmenu_entry_props(entry, &[])
        } else {
            return Err(zbus::fdo::Error::InvalidArgs(format!(
                "unknown menu item id: {id}"
            )));
        };
        props.get(&name).cloned().ok_or_else(|| {
            zbus::fdo::Error::InvalidArgs(format!("unknown menu property '{name}' for item {id}"))
        })
    }

    #[zbus(name = "Event")]
    fn event(&self, id: i32, event_id: String, _data: OwnedValue, _timestamp: u32) {
        self.handle_event(id, &event_id);
    }

    #[zbus(name = "EventGroup")]
    fn event_group(&self, events: Vec<MenuEventTuple>) -> Vec<i32> {
        let mut unknown_ids = Vec::new();
        for (id, event_id, _data, _timestamp) in events {
            let known = {
                let guard = self.shared.lock().unwrap_or_else(|err| err.into_inner());
                id == 0 || guard.menu_items.iter().any(|e| menu_entry_id(e) == id)
            };
            if known {
                self.handle_event(id, &event_id);
            } else {
                unknown_ids.push(id);
            }
        }
        unknown_ids
    }

    #[zbus(name = "AboutToShow")]
    fn about_to_show(&self, _id: i32) -> bool {
        false
    }

    #[zbus(name = "AboutToShowGroup", out_args("updatesNeeded", "idErrors"))]
    fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (Vec::new(), Vec::new())
    }

    #[zbus(signal, name = "LayoutUpdated")]
    pub(crate) async fn layout_updated(
        emitter: &SignalEmitter<'_>,
        revision: u32,
        parent: i32,
    ) -> zbus::Result<()>;
}

fn owned_value(value: Value<'_>) -> OwnedValue {
    match OwnedValue::try_from(value) {
        Ok(owned) => owned,
        Err(err) => {
            debug_assert!(false, "failed to convert zvariant Value: {err}");
            OwnedValue::from(false)
        }
    }
}

fn root_menu_props() -> MenuProps {
    let mut props = HashMap::new();
    props.insert(
        "children-display".to_string(),
        owned_value(Value::from("submenu")),
    );
    props
}

fn filter_props(props: MenuProps, property_names: &[String]) -> MenuProps {
    if property_names.is_empty() {
        return props;
    }
    props
        .into_iter()
        .filter(|(k, _)| property_names.iter().any(|wanted| wanted == k))
        .collect()
}

fn menu_entry_id(entry: &TrayMenuEntry) -> i32 {
    match entry {
        TrayMenuEntry::Label { id, .. }
        | TrayMenuEntry::Separator { id }
        | TrayMenuEntry::Action { id, .. } => *id,
    }
}

pub(crate) fn dbusmenu_entry_props(entry: &TrayMenuEntry, property_names: &[String]) -> MenuProps {
    let mut props = HashMap::new();
    match entry {
        TrayMenuEntry::Label { text, .. } => {
            props.insert("label".to_string(), owned_value(Value::from(text.as_str())));
            props.insert("enabled".to_string(), OwnedValue::from(false));
            props.insert("visible".to_string(), OwnedValue::from(true));
        }
        TrayMenuEntry::Separator { .. } => {
            props.insert("type".to_string(), owned_value(Value::from("separator")));
            props.insert("visible".to_string(), OwnedValue::from(true));
        }
        TrayMenuEntry::Action {
            text,
            enabled,
            checked,
            ..
        } => {
            props.insert("label".to_string(), owned_value(Value::from(text.as_str())));
            props.insert("enabled".to_string(), OwnedValue::from(*enabled));
            props.insert("visible".to_string(), OwnedValue::from(true));
            if let Some(is_checked) = checked {
                props.insert("toggle-type".to_string(), owned_value(Value::from("radio")));
                props.insert(
                    "toggle-state".to_string(),
                    OwnedValue::from(if *is_checked { 1i32 } else { 0i32 }),
                );
            }
        }
    }
    filter_props(props, property_names)
}

pub(crate) fn build_menu_layout_node(
    items: &[TrayMenuEntry],
    parent_id: i32,
    recursion_depth: i32,
    property_names: &[String],
) -> MenuLayoutNode {
    if parent_id == 0 {
        let props = filter_props(root_menu_props(), property_names);
        let children = if recursion_depth == 0 {
            Vec::new()
        } else {
            items
                .iter()
                .map(|entry| {
                    let node: MenuLayoutNode = (
                        menu_entry_id(entry),
                        dbusmenu_entry_props(entry, property_names),
                        Vec::new(),
                    );
                    owned_value(Value::from(node))
                })
                .collect()
        };
        return (0, props, children);
    }

    if let Some(entry) = items.iter().find(|e| menu_entry_id(e) == parent_id) {
        (
            parent_id,
            dbusmenu_entry_props(entry, property_names),
            Vec::new(),
        )
    } else {
        (parent_id, HashMap::new(), Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tray_model::{build_tray_menu_items, TraySnapshot};
    use asus_fan_core::event_log::LogLevel;

    fn sample_snapshot() -> TraySnapshot {
        TraySnapshot {
            initialized: true,
            user_mode: Some("balanced".to_string()),
            effective_profile: Some("balanced".to_string()),
            system_power_mode: "balanced".to_string(),
            cpu_temp_c: Some(52),
            cpu_rpm: Some(2400),
            gpu_label: "48°C".to_string(),
            gpu_rpm: Some(2200),
            alert_level: Some(LogLevel::Info),
            busy: false,
            can_control_hardware: true,
        }
    }

    #[test]
    fn dbusmenu_layout_node_includes_root_and_children() {
        let items = build_tray_menu_items(&sample_snapshot());
        let (root_id, root_props, children) = build_menu_layout_node(&items, 0, -1, &[]);
        assert_eq!(root_id, 0);
        assert!(root_props.contains_key("children-display"));
        assert_eq!(children.len(), items.len());
        assert!(children.iter().all(|child| child
            .downcast_ref::<zbus::zvariant::Structure<'_>>()
            .is_ok()));

        let (_, _, shallow_children) = build_menu_layout_node(&items, 0, 0, &[]);
        assert!(shallow_children.is_empty());

        let (missing_id, missing_props, missing_children) =
            build_menu_layout_node(&items, 999, -1, &[]);
        assert_eq!(missing_id, 999);
        assert!(missing_props.is_empty());
        assert!(missing_children.is_empty());
    }

    #[test]
    fn dbusmenu_entry_props_filter_and_toggle_fields() {
        let sep = TrayMenuEntry::Separator { id: 2 };
        let sep_props = dbusmenu_entry_props(&sep, &[]);
        assert!(sep_props.contains_key("type"));

        let action = TrayMenuEntry::Action {
            id: 6,
            text: "Balanced".to_string(),
            enabled: true,
            checked: Some(true),
            command: TrayCommand::SelectMode("balanced".to_string()),
        };
        let props =
            dbusmenu_entry_props(&action, &["label".to_string(), "toggle-state".to_string()]);
        assert_eq!(props.len(), 2);
        assert_eq!(
            props
                .get("label")
                .and_then(|v| v.downcast_ref::<&str>().ok()),
            Some("Balanced")
        );
        assert_eq!(
            props
                .get("toggle-state")
                .and_then(|v| v.downcast_ref::<i32>().ok()),
            Some(1)
        );
        assert!(!props.contains_key("toggle-type"));
    }
}
