use std::{
    fs,
    io::Write,
    net::TcpStream,
    path::Path,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
};

use augur_plugin_api::{
    export_plugin, EventStoreHandle, ExecutionContext, HostContext, HostOutput, PathDialogKind,
    Plugin, PluginActionRequest, PluginDiscontinuity, PluginFrame, PluginInput, PluginStateKind,
    SettingItem, SettingKind, SettingsSchema, SettingsSection, StatusEntry,
};
use crossbeam_channel::{bounded, Receiver, Sender, TrySendError};
use serde_json::{json, Value};

pub const BUNDLED_IMAGEJ_PLUGIN_JAR: &[u8] = include_bytes!("../imagej-plugin/AugurBridge_.jar");
pub const BUNDLED_IMAGEJ_PLUGIN_JAR_NAME: &str = "AugurBridge_.jar";
pub const DEFAULT_IMAGEJ_BRIDGE_PORT: u16 = 57_294;
/// Frames buffered between the plugin runtime and the socket writer. Beyond this
/// the bridge drops rather than stalling analysis, and counts the drop.
pub const IMAGEJ_FRAME_QUEUE_CAPACITY: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeStatus {
    Disconnected,
    Connecting,
    Streaming,
    Error(String),
}

#[derive(Debug)]
struct FrameEnvelope {
    width: u16,
    height: u16,
    pixels: Vec<u16>,
    nm_per_pixel: f64,
    seq: u64,
    timestamp_us: u64,
}

impl FrameEnvelope {
    fn from_plugin_frame(frame: &PluginFrame<'_>, nm_per_pixel: f64, seq: u64) -> Self {
        Self {
            width: frame.width(),
            height: frame.height(),
            pixels: frame.pixels().to_vec(),
            nm_per_pixel,
            seq,
            timestamp_us: frame.window_end_us(),
        }
    }
}

pub struct ImageJBridgePlugin {
    host: String,
    port: u16,
    jar_export_dir: String,
    last_export_status: Option<String>,
    status: Arc<Mutex<BridgeStatus>>,
    frame_tx: Option<Sender<FrameEnvelope>>,
    frame_seq: AtomicU64,
    dropped_frames: AtomicU64,
    worker: Option<JoinHandle<()>>,
}

impl Default for ImageJBridgePlugin {
    fn default() -> Self {
        Self {
            host: "127.0.0.1".into(),
            port: DEFAULT_IMAGEJ_BRIDGE_PORT,
            jar_export_dir: String::new(),
            last_export_status: None,
            status: Arc::new(Mutex::new(BridgeStatus::Disconnected)),
            frame_tx: None,
            frame_seq: AtomicU64::new(0),
            dropped_frames: AtomicU64::new(0),
            worker: None,
        }
    }
}

impl ImageJBridgePlugin {
    pub fn is_connected(&self) -> bool {
        if self.frame_tx.is_none() {
            return false;
        }
        matches!(
            *self.status.lock().unwrap(),
            BridgeStatus::Connecting | BridgeStatus::Streaming
        )
    }

    pub fn connect(&mut self) -> Result<(), String> {
        if self.is_connected() {
            return Ok(());
        }
        let host = self.host.trim().to_owned();
        if host.is_empty() {
            return Err("host must not be empty".into());
        }
        self.disconnect();

        *self.status.lock().unwrap() = BridgeStatus::Connecting;
        self.frame_seq.store(0, Ordering::Relaxed);
        self.dropped_frames.store(0, Ordering::Relaxed);

        let (tx, rx) = bounded::<FrameEnvelope>(IMAGEJ_FRAME_QUEUE_CAPACITY);
        let port = self.port;
        let status = Arc::clone(&self.status);
        let handle = thread::spawn(move || {
            run_bridge_worker(host, port, status, rx);
        });

        self.frame_tx = Some(tx);
        self.worker = Some(handle);
        Ok(())
    }

    pub fn disconnect(&mut self) {
        self.frame_tx.take();
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
        *self.status.lock().unwrap() = BridgeStatus::Disconnected;
    }

    fn export_jar(&mut self) -> Result<(), String> {
        let dir = self.jar_export_dir.trim();
        if dir.is_empty() {
            return Err("Select an ImageJ/Fiji plugins folder first.".into());
        }
        let target_dir = Path::new(dir);
        if !target_dir.is_dir() {
            return Err(format!(
                "Export directory does not exist or is not a folder: {}",
                target_dir.display()
            ));
        }
        let dest = target_dir.join(BUNDLED_IMAGEJ_PLUGIN_JAR_NAME);
        fs::write(&dest, BUNDLED_IMAGEJ_PLUGIN_JAR)
            .map_err(|err| format!("Failed to write {}: {err}", dest.display()))?;
        self.last_export_status = Some(format!(
            "Exported {} to {}. Restart ImageJ / Fiji to load it.",
            BUNDLED_IMAGEJ_PLUGIN_JAR_NAME,
            dest.display()
        ));
        Ok(())
    }
}

impl Drop for ImageJBridgePlugin {
    fn drop(&mut self) {
        self.disconnect();
    }
}

impl Plugin for ImageJBridgePlugin {
    fn name(&self) -> &'static str {
        "ImageJ Bridge"
    }

    fn description(&self) -> &'static str {
        "Streams accumulated preview frames over TCP to ImageJ / Fiji via AugurBridge_.jar."
    }

    fn input_kind(&self) -> PluginInput {
        PluginInput::FrameOnly
    }

    fn plugin_state_kind(&self) -> PluginStateKind {
        PluginStateKind::Stateless
    }

    fn reset(&mut self) {
        self.frame_seq.store(0, Ordering::Relaxed);
        self.dropped_frames.store(0, Ordering::Relaxed);
    }

    fn on_discontinuity(&mut self, reason: PluginDiscontinuity) {
        if reason == PluginDiscontinuity::Disabled {
            self.disconnect();
        }
    }

    fn process_frame(
        &mut self,
        frame: &PluginFrame<'_>,
        _output: &mut HostOutput<'_>,
        context: &mut HostContext<'_>,
        _event_store: &EventStoreHandle<'_>,
    ) {
        let Some(tx) = &self.frame_tx else {
            return;
        };

        let nm_per_pixel = context
            .stream_metadata()
            .map(|meta| meta.pixel_pitch_nm)
            .unwrap_or(1.0);
        let seq = self.frame_seq.fetch_add(1, Ordering::Relaxed) + 1;
        match tx.try_send(FrameEnvelope::from_plugin_frame(frame, nm_per_pixel, seq)) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                self.dropped_frames.fetch_add(1, Ordering::Relaxed);
            }
            Err(TrySendError::Disconnected(_)) => {
                self.frame_tx.take();
                if let Some(handle) = self.worker.take() {
                    let _ = handle.join();
                }
            }
        }
    }

    fn on_action(
        &mut self,
        request: &PluginActionRequest,
        _execution: &ExecutionContext,
    ) -> Result<(), String> {
        match request.action_id.as_str() {
            "connect" => self.connect(),
            "disconnect" => {
                self.disconnect();
                Ok(())
            }
            "export_jar" => self.export_jar(),
            other => Err(format!("unknown action: {other}")),
        }
    }

    fn settings_schema(&self) -> SettingsSchema {
        let connected = self.is_connected();
        SettingsSchema {
            sections: vec![
                SettingsSection {
                    label: "Connection".into(),
                    description: Some(
                        "Connect to ImageJ / Fiji running Plugins -> Augur -> Augur Bridge.".into(),
                    ),
                    default_open: true,
                    items: vec![
                        SettingItem {
                            key: "host".into(),
                            label: "Host".into(),
                            tooltip: Some("Target hostname or IP address for ImageJ.".into()),
                            kind: SettingKind::Text {
                                default: "127.0.0.1".into(),
                            },
                        },
                        SettingItem {
                            key: "port".into(),
                            label: "Port".into(),
                            tooltip: Some("TCP port listening inside AugurBridge_.jar.".into()),
                            kind: SettingKind::I64Drag {
                                min: 1,
                                max: 65_535,
                                default: i64::from(DEFAULT_IMAGEJ_BRIDGE_PORT),
                            },
                        },
                        SettingItem {
                            key: "connect".into(),
                            label: "Connect".into(),
                            tooltip: Some("Open TCP stream to ImageJ Bridge.".into()),
                            kind: SettingKind::Button {
                                enabled: !connected,
                            },
                        },
                        SettingItem {
                            key: "disconnect".into(),
                            label: "Disconnect".into(),
                            tooltip: Some("Close active TCP stream to ImageJ Bridge.".into()),
                            kind: SettingKind::Button { enabled: connected },
                        },
                    ],
                },
                SettingsSection {
                    label: "ImageJ Plugin".into(),
                    description: Some(
                        "Select your ImageJ / Fiji plugins folder and export AugurBridge_.jar."
                            .into(),
                    ),
                    default_open: false,
                    items: vec![
                        SettingItem {
                            key: "jar_export_dir".into(),
                            label: "Plugins folder".into(),
                            tooltip: Some("Destination folder for AugurBridge_.jar.".into()),
                            kind: SettingKind::Path {
                                dialog: PathDialogKind::Directory,
                                default: String::new(),
                            },
                        },
                        SettingItem {
                            key: "export_jar".into(),
                            label: "Export AugurBridge_.jar".into(),
                            tooltip: Some(
                                "Writes the bundled Java plugin JAR to the folder.".into(),
                            ),
                            kind: SettingKind::Button {
                                enabled: !self.jar_export_dir.trim().is_empty(),
                            },
                        },
                    ],
                },
            ],
        }
    }

    fn get_setting(&self, key: &str) -> Option<Value> {
        match key {
            "host" => Some(json!(self.host)),
            "port" => Some(json!(self.port)),
            "jar_export_dir" => Some(json!(self.jar_export_dir)),
            _ => None,
        }
    }

    fn set_setting(&mut self, key: &str, value: Value) -> Result<(), String> {
        match key {
            "host" => {
                let Some(host) = value.as_str() else {
                    return Err("host must be a string".into());
                };
                if host.trim().is_empty() {
                    return Err("host must not be empty".into());
                }
                self.host = host.trim().to_owned();
                Ok(())
            }
            "port" => {
                let Some(port) = value.as_u64() else {
                    return Err("port must be an integer".into());
                };
                if !(1..=65_535).contains(&port) {
                    return Err("port must be between 1 and 65535".into());
                }
                self.port = port as u16;
                Ok(())
            }
            "jar_export_dir" => {
                let Some(dir) = value.as_str() else {
                    return Err("jar_export_dir must be a string".into());
                };
                self.jar_export_dir = dir.trim().to_owned();
                Ok(())
            }
            _ => Err(format!("unknown setting: {key}")),
        }
    }

    fn status_entries(&self) -> Vec<StatusEntry> {
        let (status_label, status_color) = match &*self.status.lock().unwrap() {
            BridgeStatus::Disconnected => ("Disconnected".into(), None),
            BridgeStatus::Connecting => (
                format!("Connecting to {}:{}...", self.host, self.port),
                Some([217, 119, 6]),
            ),
            BridgeStatus::Streaming => (
                format!("Streaming to {}:{}", self.host, self.port),
                Some([34, 197, 94]),
            ),
            BridgeStatus::Error(err) => (format!("Error: {err}"), Some([220, 38, 38])),
        };

        let mut entries = vec![StatusEntry::LabeledValue {
            label: "Status".into(),
            value: status_label,
            color: status_color,
        }];

        let offered = self.frame_seq.load(Ordering::Relaxed);
        if offered > 0 {
            let dropped = self.dropped_frames.load(Ordering::Relaxed);
            let delivered = offered.saturating_sub(dropped);
            entries.push(StatusEntry::LabeledValue {
                label: "Frames".into(),
                value: format!("{delivered} delivered / {dropped} dropped"),
                color: (dropped > 0).then_some([217, 119, 6]),
            });
        }

        if let Some(msg) = &self.last_export_status {
            entries.push(StatusEntry::Text(msg.clone()));
        }

        entries
    }
}

export_plugin!(ImageJBridgePlugin);

fn run_bridge_worker(
    host: String,
    port: u16,
    status: Arc<Mutex<BridgeStatus>>,
    frame_rx: Receiver<FrameEnvelope>,
) {
    let mut stream = match TcpStream::connect((host.as_str(), port)) {
        Ok(stream) => stream,
        Err(err) => {
            *status.lock().unwrap() = BridgeStatus::Error(format!("connect failed: {err}"));
            return;
        }
    };
    let _ = stream.set_nodelay(true);
    *status.lock().unwrap() = BridgeStatus::Streaming;

    // Handshake: verify the bridge is alive via the text eval protocol.
    if let Err(err) = send_text_command(&mut stream, "eval return getVersion();") {
        *status.lock().unwrap() = BridgeStatus::Error(format!("handshake failed: {err}"));
        return;
    }

    while let Ok(envelope) = frame_rx.recv() {
        if let Err(err) = write_frame_packet(&mut stream, &envelope) {
            *status.lock().unwrap() = BridgeStatus::Error(format!("send frame failed: {err}"));
            return;
        }
    }

    *status.lock().unwrap() = BridgeStatus::Disconnected;
}

/// Send a binary frame to the AugurBridge plugin.
///
/// Protocol: `frame <width> <height> <nm_per_pixel> <seq> <timestamp_us>\n`
/// followed by `width * height * 2` bytes of raw 16-bit little-endian pixel data.
fn write_frame_packet<W: Write>(writer: &mut W, frame: &FrameEnvelope) -> Result<(), String> {
    writeln!(
        writer,
        "frame {} {} {} {} {}",
        frame.width, frame.height, frame.nm_per_pixel, frame.seq, frame.timestamp_us
    )
    .map_err(|err| format!("header write failed: {err}"))?;
    write_pixels(writer, &frame.pixels)?;
    writer
        .flush()
        .map_err(|err| format!("flush failed: {err}"))?;
    Ok(())
}

fn write_pixels<W: Write>(writer: &mut W, pixels: &[u16]) -> Result<(), String> {
    const PIXELS_PER_CHUNK: usize = 4096;
    let mut buf = [0u8; PIXELS_PER_CHUNK * 2];

    for chunk in pixels.chunks(PIXELS_PER_CHUNK) {
        for (dst, &pixel) in buf[..chunk.len() * 2].chunks_exact_mut(2).zip(chunk) {
            dst.copy_from_slice(&pixel.to_le_bytes());
        }
        writer
            .write_all(&buf[..chunk.len() * 2])
            .map_err(|err| format!("pixel write failed: {err}"))?;
    }

    Ok(())
}

fn send_text_command(stream: &mut TcpStream, command: &str) -> Result<(), String> {
    let line = format!("{command}\n");
    stream
        .write_all(line.as_bytes())
        .map_err(|err| format!("socket write failed: {err}"))?;
    stream
        .flush()
        .map_err(|err| format!("socket flush failed: {err}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{
        ffi::c_void,
        mem::size_of,
        sync::atomic::{AtomicU64, Ordering},
    };

    use augur_plugin_api::{
        ActionScopePayload, EventStoreHandle, ExecutionContext, FfiEventStoreHandle,
        FfiExecutionContext, FfiOutputCallbacks, FfiPluginContext, FfiPreviewFrame, FfiSlice,
        FfiString, HostContext, HostOutput, Plugin, PluginActionRequest, PluginDiscontinuity,
        PluginFrame, PluginVTable, PLUGIN_ABI_VERSION,
    };
    use crossbeam_channel::bounded;

    use super::{
        write_frame_packet, BridgeStatus, FrameEnvelope, ImageJBridgePlugin,
        BUNDLED_IMAGEJ_PLUGIN_JAR, BUNDLED_IMAGEJ_PLUGIN_JAR_NAME, IMAGEJ_FRAME_QUEUE_CAPACITY,
    };

    extern "C" {
        fn augur_plugin_vtable() -> *const PluginVTable;
    }

    unsafe extern "C" fn noop_overlay(
        _ctx: *mut c_void,
        _markers: FfiSlice<augur_plugin_api::FfiMarkerOverlayItem>,
        _dataset_id: FfiString,
        _layer_id: FfiString,
        _source_label: FfiString,
    ) {
    }

    unsafe extern "C" fn noop_warning(
        _ctx: *mut c_void,
        _source: FfiString,
        _severity: augur_plugin_api::AnalysisSeverity,
        _message: FfiString,
    ) {
    }

    unsafe extern "C" fn noop_publish(_ctx: *mut c_void, _key: FfiString, _value: FfiSlice<u8>) {}

    unsafe extern "C" fn noop_get(
        _ctx: *mut c_void,
        _key: FfiString,
        out_ptr: *mut *const u8,
        out_len: *mut usize,
    ) -> bool {
        if !out_ptr.is_null() {
            unsafe { *out_ptr = std::ptr::null() };
        }
        if !out_len.is_null() {
            unsafe { *out_len = 0 };
        }
        false
    }

    unsafe extern "C" fn noop_frame_count(_ctx: *const c_void) -> usize {
        0
    }

    unsafe extern "C" fn noop_frame_at(
        _ctx: *const c_void,
        _index: usize,
        _out: *mut augur_plugin_api::FfiEventFrame,
    ) -> bool {
        false
    }

    unsafe extern "C" fn noop_frame_range(
        _ctx: *const c_void,
        _start_us: u64,
        _end_us: u64,
        _out_start: *mut usize,
        _out_end: *mut usize,
    ) -> bool {
        false
    }

    unsafe extern "C" fn noop_oldest_ts(_ctx: *const c_void) -> u64 {
        0
    }

    fn temp_dir(label: &str) -> std::path::PathBuf {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "augur-imagej-test-{label}-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn frame_packet_writes_header_and_little_endian_pixels() {
        let frame = FrameEnvelope {
            width: 2,
            height: 1,
            pixels: vec![1, 0x0203],
            nm_per_pixel: 42.5,
            seq: 7,
            timestamp_us: 99,
        };
        let mut out = Vec::new();

        write_frame_packet(&mut out, &frame).expect("frame packet should encode");

        let expected_prefix = b"frame 2 1 42.5 7 99\n";
        assert_eq!(&out[..expected_prefix.len()], expected_prefix);
        assert_eq!(&out[expected_prefix.len()..], &[1, 0, 3, 2]);
    }

    #[test]
    fn frames_dropped_by_a_full_queue_are_counted() {
        let mut plugin = ImageJBridgePlugin::default();
        let (tx, _rx) = bounded(IMAGEJ_FRAME_QUEUE_CAPACITY);
        plugin.frame_tx = Some(tx);

        let pixels = [0u16];
        let raw_frame = FfiPreviewFrame {
            width: 1,
            height: 1,
            pixels: FfiSlice::from_slice(&pixels),
            events: FfiSlice::empty(),
            external_triggers: FfiSlice::empty(),
            window_start_us: 0,
            window_end_us: 1,
        };
        let frame = PluginFrame::new(&raw_frame);
        let mut raw_output = FfiOutputCallbacks {
            ctx: std::ptr::null_mut(),
            add_marker_overlay: noop_overlay,
            add_warning: noop_warning,
        };
        let mut raw_ctx = FfiPluginContext {
            ctx: std::ptr::null_mut(),
            publish: noop_publish,
            get: noop_get,
            publish_persistent: noop_publish,
            get_persistent: noop_get,
            execution: FfiExecutionContext::fail_closed(),
        };
        let raw_store = FfiEventStoreHandle {
            ctx: std::ptr::null(),
            frame_count: noop_frame_count,
            frame_at: noop_frame_at,
            frame_range_for_timestamps: noop_frame_range,
            oldest_timestamp_us: noop_oldest_ts,
        };
        let mut output = HostOutput::new(&mut raw_output);
        let mut context = HostContext::new(&mut raw_ctx);
        let store = EventStoreHandle::new(&raw_store);

        let sends = IMAGEJ_FRAME_QUEUE_CAPACITY + 5;
        for _ in 0..sends {
            plugin.process_frame(&frame, &mut output, &mut context, &store);
        }

        assert_eq!(plugin.frame_seq.load(Ordering::Relaxed), sends as u64);
        assert_eq!(plugin.dropped_frames.load(Ordering::Relaxed), 5);
    }

    #[test]
    fn export_jar_action_writes_bundled_jar_to_target_directory() {
        let dir = temp_dir("export-jar");
        let mut plugin = ImageJBridgePlugin::default();
        plugin
            .set_setting("jar_export_dir", serde_json::json!(dir.to_string_lossy()))
            .expect("setting path should succeed");
        plugin
            .on_action(
                &PluginActionRequest {
                    request_id: 1,
                    action_id: "export_jar".into(),
                    scope: ActionScopePayload::Plugin,
                    params: serde_json::Value::Null,
                },
                &ExecutionContext::fail_closed(),
            )
            .expect("export_jar action should succeed");

        let written = std::fs::read(dir.join(BUNDLED_IMAGEJ_PLUGIN_JAR_NAME)).expect("jar written");
        assert_eq!(written, BUNDLED_IMAGEJ_PLUGIN_JAR);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn disabled_discontinuity_disconnects_active_queue() {
        let mut plugin = ImageJBridgePlugin::default();
        let (tx, _rx) = bounded(4);
        plugin.frame_tx = Some(tx);
        *plugin.status.lock().unwrap() = BridgeStatus::Streaming;
        assert!(plugin.is_connected());

        plugin.on_discontinuity(PluginDiscontinuity::Disabled);
        assert!(!plugin.is_connected());
        assert_eq!(*plugin.status.lock().unwrap(), BridgeStatus::Disconnected);
    }

    #[test]
    fn exported_vtable_matches_abi_v7_contract() {
        let vtable = unsafe { &*augur_plugin_vtable() };
        assert_eq!(vtable.abi_version, PLUGIN_ABI_VERSION);
        assert_eq!(vtable.vtable_size, size_of::<PluginVTable>());
        assert!(vtable.control_vtable.is_null());

        let instance = unsafe { (vtable.create)() };
        assert!(!instance.is_null());

        let req = serde_json::to_vec(&PluginActionRequest {
            request_id: 7,
            action_id: "disconnect".into(),
            scope: ActionScopePayload::Plugin,
            params: serde_json::Value::Null,
        })
        .unwrap();
        let mut err_ptr: *const u8 = std::ptr::null();
        let mut err_len = 0usize;
        let ok = unsafe {
            (vtable.on_action)(
                instance,
                FfiSlice::from_slice(&req),
                FfiExecutionContext::fail_closed(),
                &mut err_ptr,
                &mut err_len,
            )
        };
        assert!(ok);
        assert_eq!(err_len, 0);

        unsafe { (vtable.destroy)(instance) };
    }
}
