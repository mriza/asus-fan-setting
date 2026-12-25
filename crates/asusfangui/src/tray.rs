//! D-Bus single-instance ownership, StatusNotifierItem (SNI), and DBusMenu tray backend.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use futures_lite::future::block_on;
use futures_lite::StreamExt;
use zbus::connection::Builder as ConnectionBuilder;
use zbus::fdo::{NameOwnerChanged, RequestNameFlags, RequestNameReply};
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedValue, Value};
use zbus::{interface, Connection, MatchRule, MessageStream};

use crate::tray_model::{
    build_tray_menu_items, decode_png_to_argb32, format_tray_tooltip, TrayCommand, TrayMenuEntry,
    TraySnapshot,
};

pub const SINGLE_INSTANCE_BUS_NAME: &str = "io.github.mriza.AsusFanSwitcher";
pub const SINGLE_INSTANCE_OBJECT_PATH: &str = "/io/github/mriza/AsusFanSwitcher";

const SNI_OBJECT_PATH: &str = "/StatusNotifierItem";
const MENU_OBJECT_PATH: &str = "/MenuBar";
const WATCHER_BUS_NAME: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_OBJECT_PATH: &str = "/StatusNotifierWatcher";
const DBUS_BUS_NAME: &str = "org.freedesktop.DBus";
const DBUS_OBJECT_PATH: &str = "/org/freedesktop/DBus";

const DBUS_METHOD_TIMEOUT: Duration = Duration::from_secs(2);
const MINIMIZED_WATCHER_WAIT: Duration = Duration::from_secs(5);
const MINIMIZED_WATCHER_POLL: Duration = Duration::from_millis(250);

type IconPixmap = Vec<(i32, i32, Vec<u8>)>;
type ToolTipTuple = (String, IconPixmap, String, String);
type MenuProps = HashMap<String, OwnedValue>;
type MenuLayoutNode = (i32, MenuProps, Vec<OwnedValue>);
type MenuEventTuple = (i32, String, OwnedValue, u32);

/// Result of attempting to acquire single-instance ownership and start the tray backend.
pub enum StartupOutcome {
    AlreadyRunning,
    Started {
        tray: TrayHandle,
        commands: mpsc::Receiver<TrayCommand>,
        available_at_start: bool,
    },
}

/// Thread-safe handle to the background `"asusfan-tray"` D-Bus worker.
pub struct TrayHandle {
    available: Arc<AtomicBool>,
    worker: Mutex<Option<TrayWorker>>,
}

struct TrayWorker {
    events_tx: mpsc::Sender<TrayEvent>,
    thread: JoinHandle<()>,
}

enum TrayEvent {
    UpdateSnapshot(TraySnapshot),
    WatcherChanged { has_owner: bool },
    Shutdown,
}

enum InitResult {
    AlreadyRunning,
    Disconnected,
    Started { available_at_start: bool },
}

struct TraySharedState {
    tooltip: String,
    menu_items: Vec<TrayMenuEntry>,
    revision: u32,
}

impl TraySharedState {
    fn from_snapshot(snapshot: &TraySnapshot) -> Self {
        Self {
            tooltip: format_tray_tooltip(snapshot),
            menu_items: build_tray_menu_items(snapshot),
            revision: 1,
        }
    }
}

impl TrayHandle {
    fn disconnected() -> Self {
        Self {
            available: Arc::new(AtomicBool::new(false)),
            worker: Mutex::new(None),
        }
    }

    /// Return whether a `StatusNotifierWatcher` currently has this tray item registered.
    pub fn is_available(&self) -> bool {
        self.available.load(Ordering::Acquire)
    }

    /// Push a new UI/controller snapshot to the tray thread.
    ///
    /// D-Bus `NewToolTip` and `LayoutUpdated` signals are emitted only when the rendered
    /// tooltip text or menu entries actually differ from the previously published state.
    pub fn update_snapshot(&self, snapshot: TraySnapshot) {
        let guard = self.worker.lock().unwrap_or_else(|err| err.into_inner());
        if let Some(worker) = guard.as_ref() {
            let _ = worker.events_tx.send(TrayEvent::UpdateSnapshot(snapshot));
        }
    }

    /// Idempotently stop the tray thread, release `SINGLE_INSTANCE_BUS_NAME`, and drop D-Bus state.
    pub fn shutdown(&self) {
        self.available.store(false, Ordering::Release);
        let worker = {
            let mut guard = self.worker.lock().unwrap_or_else(|err| err.into_inner());
            guard.take()
        };
        if let Some(worker) = worker {
            let _ = worker.events_tx.send(TrayEvent::Shutdown);
            let _ = worker.thread.join();
        }
    }
}

impl Drop for TrayHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct SingleInstanceIface {
    cmd_tx: mpsc::Sender<TrayCommand>,
}

#[interface(name = "io.github.mriza.AsusFanSwitcher")]
impl SingleInstanceIface {
    #[zbus(name = "Present")]
    fn present(&self) {
        let _ = self.cmd_tx.send(TrayCommand::ShowMainWindow);
    }
}

struct StatusNotifierItemIface {
    shared: Arc<Mutex<TraySharedState>>,
    icon_theme_path: String,
    icon_pixmap: IconPixmap,
    cmd_tx: mpsc::Sender<TrayCommand>,
}

#[interface(name = "org.kde.StatusNotifierItem")]
impl StatusNotifierItemIface {
    #[zbus(property, name = "Category")]
    fn category(&self) -> String {
        "Hardware".to_string()
    }

    #[zbus(property, name = "Id")]
    fn id(&self) -> String {
        "asusfangui".to_string()
    }

    #[zbus(property, name = "Title")]
    fn title(&self) -> String {
        "ASUS Fan Curve Switcher".to_string()
    }

    #[zbus(property, name = "Status")]
    fn status(&self) -> String {
        "Active".to_string()
    }

    #[zbus(property, name = "WindowId")]
    fn window_id(&self) -> u32 {
        0
    }

    #[zbus(property, name = "IconName")]
    fn icon_name(&self) -> String {
        "asusfangui".to_string()
    }

    #[zbus(property, name = "IconThemePath")]
    fn icon_theme_path(&self) -> String {
        self.icon_theme_path.clone()
    }

    #[zbus(property, name = "IconPixmap")]
    fn icon_pixmap(&self) -> IconPixmap {
        self.icon_pixmap.clone()
    }

    #[zbus(property, name = "Menu")]
    fn menu(&self) -> ObjectPath<'static> {
        ObjectPath::from_static_str_unchecked(MENU_OBJECT_PATH)
    }

    #[zbus(property, name = "ItemIsMenu")]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[zbus(property, name = "ToolTip")]
    fn tool_tip(&self) -> ToolTipTuple {
        let description = self
            .shared
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .tooltip
            .clone();
        (
            "asusfangui".to_string(),
            Vec::new(),
            "ASUS Fan Curve Switcher".to_string(),
            description,
        )
    }

    #[zbus(name = "Activate")]
    fn activate(&self, _x: i32, _y: i32) {
        let _ = self.cmd_tx.send(TrayCommand::ToggleMainWindow);
    }

    #[zbus(name = "SecondaryActivate")]
    fn secondary_activate(&self, _x: i32, _y: i32) {
        let _ = self.cmd_tx.send(TrayCommand::ToggleMainWindow);
    }

    #[zbus(name = "ContextMenu")]
    fn context_menu(&self, _x: i32, _y: i32) {
        // Host reads and presents the DBusMenu exported at `/MenuBar`.
    }

    #[zbus(name = "Scroll")]
    fn scroll(&self, _delta: i32, _orientation: &str) {}

    #[zbus(signal, name = "NewToolTip")]
    async fn new_tool_tip(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    // Part of the org.kde.StatusNotifierItem D-Bus introspection contract.
    #[allow(dead_code)]
    #[zbus(signal, name = "NewStatus")]
    async fn new_status(emitter: &SignalEmitter<'_>, status: &str) -> zbus::Result<()>;

    // Part of the org.kde.StatusNotifierItem D-Bus introspection contract.
    #[allow(dead_code)]
    #[zbus(signal, name = "NewIcon")]
    async fn new_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

struct DBusMenuIface {
    shared: Arc<Mutex<TraySharedState>>,
    icon_theme_path: Vec<String>,
    cmd_tx: mpsc::Sender<TrayCommand>,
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
    async fn layout_updated(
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

fn dbusmenu_entry_props(entry: &TrayMenuEntry, property_names: &[String]) -> MenuProps {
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

fn build_menu_layout_node(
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

fn decode_icon_pixmap(icon_png: &[u8]) -> IconPixmap {
    if icon_png.is_empty() {
        return Vec::new();
    }
    match decode_png_to_argb32(icon_png) {
        Ok((width, height, argb)) => vec![(width, height, argb)],
        Err(err) => {
            eprintln!("asusfangui: failed to decode tray icon PNG: {err}");
            Vec::new()
        }
    }
}

async fn connect_session() -> zbus::Result<Connection> {
    ConnectionBuilder::session()?
        .method_timeout(DBUS_METHOD_TIMEOUT)
        .build()
        .await
}

async fn watcher_has_owner(conn: &Connection) -> bool {
    let reply = conn
        .call_method(
            Some(DBUS_BUS_NAME),
            DBUS_OBJECT_PATH,
            Some(DBUS_BUS_NAME),
            "NameHasOwner",
            &(WATCHER_BUS_NAME,),
        )
        .await;
    match reply {
        Ok(msg) => msg.body().deserialize::<bool>().unwrap_or(false),
        Err(_) => false,
    }
}

async fn register_status_notifier_item(conn: &Connection) -> bool {
    match conn
        .call_method(
            Some(WATCHER_BUS_NAME),
            WATCHER_OBJECT_PATH,
            Some(WATCHER_BUS_NAME),
            "RegisterStatusNotifierItem",
            &(SNI_OBJECT_PATH,),
        )
        .await
    {
        Ok(_) => true,
        Err(err) => {
            eprintln!("asusfangui: failed to register StatusNotifierItem: {err}");
            false
        }
    }
}

async fn call_present_on_existing(conn: &Connection) {
    if let Err(err) = conn
        .call_method(
            Some(SINGLE_INSTANCE_BUS_NAME),
            SINGLE_INSTANCE_OBJECT_PATH,
            Some(SINGLE_INSTANCE_BUS_NAME),
            "Present",
            &(),
        )
        .await
    {
        eprintln!("asusfangui: failed to present existing instance: {err}");
    }
}

async fn create_watcher_stream(conn: &Connection) -> zbus::Result<MessageStream> {
    let rule = MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender(DBUS_BUS_NAME)?
        .interface(DBUS_BUS_NAME)?
        .member("NameOwnerChanged")?
        .add_arg(WATCHER_BUS_NAME)?
        .build();
    MessageStream::for_match_rule(rule, conn, Some(16)).await
}

/// Start the D-Bus single-instance, SNI, and DBusMenu tray backend, or present an existing one.
pub fn start_tray_or_present(
    initial: TraySnapshot,
    icon_png: Vec<u8>,
    icon_theme_path: Option<PathBuf>,
    minimized: bool,
) -> StartupOutcome {
    let (cmd_tx, cmd_rx) = mpsc::channel();
    let (events_tx, events_rx) = mpsc::channel();
    let (init_tx, init_rx) = mpsc::sync_channel(1);
    let available = Arc::new(AtomicBool::new(false));
    let thread_available = Arc::clone(&available);
    let thread_events_tx = events_tx.clone();

    let spawn_result = thread::Builder::new()
        .name("asusfan-tray".to_string())
        .spawn(move || {
            run_tray_thread(
                initial,
                icon_png,
                icon_theme_path,
                minimized,
                cmd_tx,
                thread_events_tx,
                events_rx,
                thread_available,
                init_tx,
            );
        });

    let thread = match spawn_result {
        Ok(handle) => handle,
        Err(err) => {
            eprintln!("asusfangui: failed to spawn tray thread: {err}");
            return StartupOutcome::Started {
                tray: TrayHandle::disconnected(),
                commands: cmd_rx,
                available_at_start: false,
            };
        }
    };

    match init_rx.recv() {
        Ok(InitResult::AlreadyRunning) => {
            let _ = thread.join();
            StartupOutcome::AlreadyRunning
        }
        Ok(InitResult::Disconnected) | Err(_) => {
            let _ = thread.join();
            StartupOutcome::Started {
                tray: TrayHandle::disconnected(),
                commands: cmd_rx,
                available_at_start: false,
            }
        }
        Ok(InitResult::Started { available_at_start }) => StartupOutcome::Started {
            tray: TrayHandle {
                available,
                worker: Mutex::new(Some(TrayWorker { events_tx, thread })),
            },
            commands: cmd_rx,
            available_at_start,
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn run_tray_thread(
    initial: TraySnapshot,
    icon_png: Vec<u8>,
    icon_theme_path: Option<PathBuf>,
    minimized: bool,
    cmd_tx: mpsc::Sender<TrayCommand>,
    events_tx: mpsc::Sender<TrayEvent>,
    events_rx: mpsc::Receiver<TrayEvent>,
    available: Arc<AtomicBool>,
    init_tx: mpsc::SyncSender<InitResult>,
) {
    let conn = match block_on(connect_session()) {
        Ok(conn) => conn,
        Err(err) => {
            eprintln!("asusfangui: session D-Bus unavailable ({err}); running without tray");
            let _ = init_tx.send(InitResult::Disconnected);
            return;
        }
    };

    let shared = Arc::new(Mutex::new(TraySharedState::from_snapshot(&initial)));
    let icon_pixmap = decode_icon_pixmap(&icon_png);
    let icon_theme_str = icon_theme_path
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let menu_icon_theme = if icon_theme_str.is_empty() {
        Vec::new()
    } else {
        vec![icon_theme_str.clone()]
    };

    let setup_result: zbus::Result<()> = block_on(async {
        let object_server = conn.object_server();
        object_server
            .at(
                SINGLE_INSTANCE_OBJECT_PATH,
                SingleInstanceIface {
                    cmd_tx: cmd_tx.clone(),
                },
            )
            .await?;
        object_server
            .at(
                SNI_OBJECT_PATH,
                StatusNotifierItemIface {
                    shared: Arc::clone(&shared),
                    icon_theme_path: icon_theme_str,
                    icon_pixmap,
                    cmd_tx: cmd_tx.clone(),
                },
            )
            .await?;
        object_server
            .at(
                MENU_OBJECT_PATH,
                DBusMenuIface {
                    shared: Arc::clone(&shared),
                    icon_theme_path: menu_icon_theme,
                    cmd_tx: cmd_tx.clone(),
                },
            )
            .await?;
        Ok(())
    });

    if let Err(err) = setup_result {
        eprintln!("asusfangui: failed to export D-Bus tray interfaces: {err}");
        let _ = block_on(conn.close());
        let _ = init_tx.send(InitResult::Disconnected);
        return;
    }

    let owns_name = match block_on(conn.request_name_with_flags(
        SINGLE_INSTANCE_BUS_NAME,
        RequestNameFlags::DoNotQueue.into(),
    )) {
        Ok(RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner) => true,
        Ok(RequestNameReply::Exists | RequestNameReply::InQueue) | Err(zbus::Error::NameTaken) => {
            false
        }
        Err(err) => {
            eprintln!("asusfangui: failed to request single-instance D-Bus name: {err}");
            let _ = block_on(conn.close());
            let _ = init_tx.send(InitResult::Disconnected);
            return;
        }
    };

    if !owns_name {
        if !minimized {
            block_on(call_present_on_existing(&conn));
        }
        let _ = block_on(conn.close());
        let _ = init_tx.send(InitResult::AlreadyRunning);
        return;
    }

    // Subscribe to NameOwnerChanged BEFORE checking NameHasOwner so we cannot miss a watcher
    // appearing between the initial check and signal subscription.
    let watcher_stream = match block_on(create_watcher_stream(&conn)) {
        Ok(stream) => Some(stream),
        Err(err) => {
            eprintln!("asusfangui: failed to subscribe to StatusNotifierWatcher changes: {err}");
            None
        }
    };

    let mut available_at_start = if block_on(watcher_has_owner(&conn)) {
        block_on(register_status_notifier_item(&conn))
    } else {
        false
    };

    if !available_at_start && minimized {
        let deadline = Instant::now() + MINIMIZED_WATCHER_WAIT;
        while Instant::now() < deadline {
            thread::sleep(MINIMIZED_WATCHER_POLL);
            if Instant::now() >= deadline {
                break;
            }
            if block_on(watcher_has_owner(&conn)) && Instant::now() < deadline {
                if block_on(register_status_notifier_item(&conn)) {
                    available_at_start = true;
                }
                break;
            }
        }
    }

    available.store(available_at_start, Ordering::Release);

    let watch_thread = watcher_stream.and_then(|mut stream| {
        thread::Builder::new()
            .name("asusfan-tray-watch".to_string())
            .spawn(move || {
                block_on(async move {
                    while let Some(msg_result) = stream.next().await {
                        let Ok(msg) = msg_result else {
                            break;
                        };
                        let Some(signal) = NameOwnerChanged::from_message(msg) else {
                            continue;
                        };
                        let Ok(args) = signal.args() else {
                            continue;
                        };
                        if args.name().as_str() != WATCHER_BUS_NAME {
                            continue;
                        }
                        let has_owner = args
                            .new_owner()
                            .as_ref()
                            .is_some_and(|owner| !owner.is_empty());
                        if events_tx
                            .send(TrayEvent::WatcherChanged { has_owner })
                            .is_err()
                        {
                            break;
                        }
                    }
                });
            })
            .ok()
    });

    let sni_emitter = SignalEmitter::new(&conn, SNI_OBJECT_PATH).ok();
    let menu_emitter = SignalEmitter::new(&conn, MENU_OBJECT_PATH).ok();

    let _ = init_tx.send(InitResult::Started { available_at_start });

    while let Ok(event) = events_rx.recv() {
        match event {
            TrayEvent::UpdateSnapshot(snapshot) => {
                let new_tooltip = format_tray_tooltip(&snapshot);
                let new_menu = build_tray_menu_items(&snapshot);
                let (tooltip_changed, menu_revision) = {
                    let mut guard = shared.lock().unwrap_or_else(|err| err.into_inner());
                    let tooltip_changed = guard.tooltip != new_tooltip;
                    if tooltip_changed {
                        guard.tooltip = new_tooltip;
                    }
                    let menu_revision = if guard.menu_items != new_menu {
                        guard.menu_items = new_menu;
                        guard.revision = guard.revision.wrapping_add(1);
                        Some(guard.revision)
                    } else {
                        None
                    };
                    (tooltip_changed, menu_revision)
                };

                if tooltip_changed {
                    if let Some(emitter) = sni_emitter.as_ref() {
                        let _ = block_on(StatusNotifierItemIface::new_tool_tip(emitter));
                    }
                }
                if let Some(revision) = menu_revision {
                    if let Some(emitter) = menu_emitter.as_ref() {
                        let _ = block_on(DBusMenuIface::layout_updated(emitter, revision, 0));
                    }
                }
            }
            TrayEvent::WatcherChanged { has_owner } => {
                if has_owner {
                    let registered = block_on(register_status_notifier_item(&conn));
                    available.store(registered, Ordering::Release);
                    if registered {
                        let _ = cmd_tx.send(TrayCommand::WatcherAvailable);
                    }
                } else {
                    available.store(false, Ordering::Release);
                    let _ = cmd_tx.send(TrayCommand::WatcherLost);
                }
            }
            TrayEvent::Shutdown => break,
        }
    }

    available.store(false, Ordering::Release);
    drop(sni_emitter);
    drop(menu_emitter);
    let _ = block_on(conn.release_name(SINGLE_INSTANCE_BUS_NAME));
    let _ = block_on(conn.close());
    if let Some(handle) = watch_thread {
        let _ = handle.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
        }
    }

    #[test]
    fn disconnected_tray_handle_is_noop_and_idempotent() {
        let handle = TrayHandle::disconnected();
        assert!(!handle.is_available());
        handle.update_snapshot(sample_snapshot());
        handle.shutdown();
        handle.shutdown();
        assert!(!handle.is_available());
    }

    #[test]
    fn decode_icon_pixmap_handles_empty_and_invalid_png() {
        assert!(decode_icon_pixmap(&[]).is_empty());
        assert!(decode_icon_pixmap(b"not a png").is_empty());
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
