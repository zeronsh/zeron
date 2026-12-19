#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals, unused_mut, unused_variables, unused_unsafe, dead_code)]
#![allow(clippy::all)]

use std::{ffi::c_void, ptr};

use wasmtime::{AsContextMut, Caller, Linker, Val};

use super::special::*;
use super::{Calls, Edge, Guest, Inside, PACKED, enter, free_calls, resolved, store, target};

pub(super) const ZGX_ANIME_CALLBACK: u32 = 5;
pub(super) const ZGX_ANIME_DRAG_FN: u32 = 16;
pub(super) const ZGX_ANIME_NUM_FN: u32 = 6;
pub(super) const ZGX_ANIME_TARGET_FN: u32 = 7;
pub(super) const ZGX_FN_RESOLVED: u64 = u64::MAX;
pub(super) const EXTRA_ANIM: u16 = 0xf900;
pub(super) const EXTRA_BG_SHADER: u16 = 0xf710;
pub(super) const EXTRA_COMMANDS: u16 = 0xfb15;
pub(super) const EXTRA_EACH_LIST: u16 = 0xf116;
pub(super) const EXTRA_FIELD: u16 = 0xf317;
pub(super) const EXTRA_FX: u16 = 0xf721;
pub(super) const EXTRA_GPU_VIEW: u16 = 0xf722;
pub(super) const EXTRA_GRID_COLUMNS: u16 = 0xfb05;
pub(super) const EXTRA_KEYMAP: u16 = 0xf232;
pub(super) const EXTRA_LAYER_SHADER: u16 = 0xf713;
pub(super) const EXTRA_MAP: u16 = 0xf505;
pub(super) const EXTRA_MAP_TO: u16 = 0xf506;
pub(super) const EXTRA_MASK: u16 = 0xf70e;
pub(super) const EXTRA_PROVIDE: u16 = 0xf502;
pub(super) const EXTRA_REF: u16 = 0xf500;
pub(super) const EXTRA_SCENE: u16 = 0xfc04;
pub(super) const EXTRA_SCROLLBAR_STYLE: u16 = 0xf119;
pub(super) const EXTRA_SRC: u16 = 0xf700;
pub(super) const EXTRA_SURFACE: u16 = 0xfa01;
pub(super) const EXTRA_SWITCH_KEEP_FOCUS: u16 = 0xf11d;
pub(super) const EXTRA_TABS_ITEMS: u16 = 0xf30d;
pub(super) const EXTRA_TERM: u16 = 0xfc00;
pub(super) const EXTRA_THEME: u16 = 0xf11f;
pub(super) const EXTRA_VARIANT: u16 = 0xf007;
pub(super) const EXTRA_WEB: u16 = 0xfc01;
pub(super) const TAG_BOOL: u8 = 5;
pub(super) const TAG_COLOR: u8 = 3;
pub(super) const TAG_CORNERS: u8 = 16;
pub(super) const TAG_FN: u8 = 9;
pub(super) const TAG_GRADIENT: u8 = 17;
pub(super) const TAG_INDEX: u8 = 12;
pub(super) const TAG_LAYERS: u8 = 21;
pub(super) const TAG_NUM: u8 = 1;
pub(super) const TAG_PAIR: u8 = 15;
pub(super) const TAG_PERCENT: u8 = 2;
pub(super) const TAG_RADIAL: u8 = 18;
pub(super) const TAG_SHADOWS: u8 = 19;
pub(super) const TAG_STATE_BOOL: u8 = 13;
pub(super) const TAG_STATE_F32: u8 = 10;
pub(super) const TAG_STATE_INT: u8 = 7;
pub(super) const TAG_STATE_NUM: u8 = 8;
pub(super) const TAG_STATE_STR: u8 = 14;
pub(super) const TAG_STATE_TEXT: u8 = 20;
pub(super) const TAG_STR: u8 = 6;
pub(super) const TAG_TOKEN: u8 = 4;
pub(super) const TAG_WORD: u8 = 11;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_rs_RawAtom {
    pub key_: H_zgx_str,
    pub from: u64,
    pub to: u64,
    pub data: H_zgx_str,
    pub bg: H_zgx_str,
    pub name: H_zgx_str,
    pub style: *mut c_void,
    pub style_len: usize,
}

pub(super) const S_rs_RawAtom: u32 = 96;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_rs_RawBackgroundLayer {
    pub angle: f32,
    pub stops: *mut c_void,
    pub stop_count: usize,
    pub bg_image: H_zgx_str,
    pub bg_size: H_zgx_str,
    pub bg_position: H_zgx_str,
    pub bg_repeat: H_zgx_str,
    pub bg_clip: H_zgx_str,
    pub bg_origin: H_zgx_str,
    pub bg_attachment: H_zgx_str,
}

pub(super) const S_rs_RawBackgroundLayer: u32 = 128;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_rs_RawFormField {
    pub value_tag: u8,
    pub value: *mut c_void,
    pub touched: *mut c_void,
    pub error: *mut c_void,
    pub r#ref: *mut c_void,
    pub submit: *mut c_void,
    pub data: *mut c_void,
    pub user: *mut c_void,
}

pub(super) const S_rs_RawFormField: u32 = 32;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_rs_RawLineInset {
    pub left: f32,
    pub above: f32,
    pub below: f32,
    pub group: i64,
    pub hidden: bool,
    pub nowrap: bool,
}

pub(super) const S_rs_RawLineInset: u32 = 32;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_rs_RawLineMark {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h_: f32,
    pub bottom: f32,
    pub radius: f32,
    pub border_width: f32,
    pub label_size: f32,
    pub fill: u32,
    pub border_color: u32,
    pub label_color: u32,
    pub fill_tag: u8,
    pub border_tag: u8,
    pub label_tag: u8,
    pub flags: u8,
    pub label: H_zgx_str,
}

pub(super) const S_rs_RawLineMark: u32 = 64;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_rs_RawLostAtom {
    pub atom: H_rs_RawAtom,
    pub label: H_zgx_str,
}

pub(super) const S_rs_RawLostAtom: u32 = 112;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_rs_RawRange {
    pub from: u64,
    pub to: u64,
    pub color: u32,
    pub color_tag: u8,
    pub style: u8,
    pub _pad: [u8; 2],
}

pub(super) const S_rs_RawRange: u32 = 24;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_rs_RawSelectedRows {
    pub list: H_zgx_str,
    pub first: u64,
    pub last: u64,
}

pub(super) const S_rs_RawSelectedRows: u32 = 32;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_rs_RawSelectionCopy {
    pub text: H_zgx_str,
    pub html: H_zgx_str,
    pub leaves: *mut c_void,
    pub leaves_len: usize,
    pub rows: *mut c_void,
    pub rows_len: usize,
}

pub(super) const S_rs_RawSelectionCopy: u32 = 64;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_rs_RawShadow {
    pub x: f32,
    pub y: f32,
    pub blur: f32,
    pub spread: f32,
    pub rgba: u32,
}

pub(super) const S_rs_RawShadow: u32 = 20;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_rs_RawSpan {
    pub from: u32,
    pub to: u32,
    pub color: u32,
    pub bg: u32,
    pub size: f32,
    pub line_height: f32,
    pub weight: u16,
    pub color_tag: u8,
    pub bg_tag: u8,
    pub flags: u8,
    pub _pad: [u8; 3],
}

pub(super) const S_rs_RawSpan: u32 = 32;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_rs_RawStop {
    pub offset: f32,
    pub rgba: u32,
}

pub(super) const S_rs_RawStop: u32 = 8;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_anime_state {
    pub name: H_zgx_str,
    pub state: *mut c_void,
}

pub(super) const S_zgx_anime_state: u32 = 24;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_anime_value {
    pub tag: u32,
    pub num: f64,
    pub text: *mut c_void,
    pub len: usize,
    pub ptr: *mut c_void,
    pub data: *mut c_void,
    pub user: *mut c_void,
}

pub(super) const S_zgx_anime_value: u32 = 48;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_app_command {
    pub id: H_zgx_str,
    pub title: H_zgx_str,
    pub menu: H_zgx_str,
    pub key_: H_zgx_str,
    pub flags: u32,
    pub key_state: *mut c_void,
}

pub(super) const S_zgx_app_command: u32 = 72;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_app_options {
    pub window: H_zgx_window_options,
    pub application_id: H_zgx_str,
    pub desktop_id: H_zgx_str,
    pub keep_running: bool,
    pub on_event: *mut c_void,
    pub data: *mut c_void,
    pub user: *mut c_void,
}

pub(super) const S_zgx_app_options: u32 = 232;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_atom {
    pub key_: H_zgx_str,
    pub from: u64,
    pub to: u64,
    pub data: H_zgx_str,
    pub bg: H_zgx_str,
    pub name: H_zgx_str,
}

pub(super) const S_zgx_atom: u32 = 80;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_audio_clip {
    pub src: H_zgx_str,
    pub from: u64,
    pub timed: bool,
    pub duration: u64,
    pub trim: u64,
    pub volume: f64,
    pub fade_in: u64,
    pub fade_out: u64,
    pub looped: bool,
    pub optional: bool,
    pub volumes: *mut c_void,
    pub volumes_len: usize,
}

pub(super) const S_zgx_audio_clip: u32 = 88;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_audio_config {
    pub rate: u32,
    pub channels: u32,
    pub voices: u32,
    pub limiter: f32,
    pub interpolation: u32,
    pub gain: f32,
}

pub(super) const S_zgx_audio_config: u32 = 24;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_bars {
    pub count: usize,
    pub low: f32,
    pub high: f32,
    pub floor_db: f32,
}

pub(super) const S_zgx_bars: u32 = 24;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_camera {
    pub position: [f32; 3],
    pub target: [f32; 3],
    pub fov: f32,
    pub near: f32,
    pub far: f32,
    pub orthographic: bool,
}

pub(super) const S_zgx_camera: u32 = 40;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_clipboard {
    pub text: H_zgx_str,
    pub html: H_zgx_str,
    pub has_html: bool,
    pub types: *mut c_void,
    pub type_count: usize,
    pub image: *mut c_void,
    pub image_len: usize,
}

pub(super) const S_zgx_clipboard: u32 = 64;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_composition_info {
    pub id: H_zgx_str,
    pub width: f32,
    pub height: f32,
    pub fps: f64,
    pub duration: u64,
    pub props: H_zgx_str,
    pub defaults: H_zgx_str,
    pub schema: H_zgx_str,
}

pub(super) const S_zgx_composition_info: u32 = 88;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_cone {
    pub inner: f32,
    pub outer: f32,
    pub outer_gain: f32,
}

pub(super) const S_zgx_cone: u32 = 12;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_custom_effect {
    pub parameters: *mut c_void,
    pub count: usize,
    pub prepare: *mut c_void,
    pub process: *mut c_void,
    pub tail: *mut c_void,
    pub data: *mut c_void,
    pub user: *mut c_void,
    pub free: *mut c_void,
    pub side: *mut c_void,
}

pub(super) const S_zgx_custom_effect: u32 = 48;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_display {
    pub index: u32,
    pub name: H_zgx_str,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale: f64,
    pub refresh_hz: f64,
    pub primary: bool,
}

pub(super) const S_zgx_display: u32 = 64;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_drag {
    pub x: f32,
    pub y: f32,
    pub local_x: f32,
    pub local_y: f32,
    pub width: f32,
    pub height: f32,
    pub grab_x: f32,
    pub grab_y: f32,
    pub dropped: bool,
}

pub(super) const S_zgx_drag: u32 = 36;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_effect {
    pub kind: u32,
    pub values: [f32; 8],
    pub states: [*mut c_void; 8],
    pub slope: u32,
    pub longest: f32,
}

pub(super) const S_zgx_effect: u32 = 76;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_effect_parameter {
    pub name: H_zgx_str,
    pub default_value: f32,
    pub min: f32,
    pub max: f32,
    pub wraps: bool,
}

pub(super) const S_zgx_effect_parameter: u32 = 32;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_emitter {
    pub falloff: H_zgx_falloff,
    pub coned: bool,
    pub cone: H_zgx_cone,
    pub facing: [f32; 3],
    pub gain: f32,
    pub doppler: f32,
}

pub(super) const S_zgx_emitter: u32 = 64;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_encode_options {
    pub format: u32,
    pub output: H_zgx_str,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub quality: u32,
    pub audio: H_zgx_str,
    pub first_index: usize,
}

pub(super) const S_zgx_encode_options: u32 = 72;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_event {
    pub kind: u32,
    pub flags: u32,
    pub clicks: u32,
    pub button: u32,
    pub x: f32,
    pub y: f32,
    pub local_x: f32,
    pub local_y: f32,
    pub dx: f32,
    pub dy: f32,
    pub scale: f32,
    pub width: f32,
    pub height: f32,
    pub key_: *mut c_void,
    pub key_len: usize,
    pub code: *mut c_void,
    pub code_len: usize,
}

pub(super) const S_zgx_event: u32 = 80;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_falloff {
    pub kind: u32,
    pub reference: f32,
    pub max: f32,
    pub rolloff: f32,
    pub curve: *mut c_void,
    pub data: *mut c_void,
    pub user: *mut c_void,
}

pub(super) const S_zgx_falloff: u32 = 28;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_fetch_calls {
    pub done: *mut c_void,
    pub chunk: *mut c_void,
    pub event: *mut c_void,
    pub progress: *mut c_void,
    pub data: *mut c_void,
    pub user: *mut c_void,
}

pub(super) const S_zgx_fetch_calls: u32 = 24;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_filter {
    pub name: H_zgx_str,
    pub extensions: H_zgx_str,
}

pub(super) const S_zgx_filter: u32 = 32;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_find_status {
    pub open: bool,
    pub done: bool,
    pub count: u64,
    pub current: i64,
}

pub(super) const S_zgx_find_status: u32 = 24;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_foreground {
    pub name: H_zgx_str,
    pub pid: u32,
    pub idle: bool,
    pub has_status: bool,
    pub status: H_zgx_program_status,
}

pub(super) const S_zgx_foreground: u32 = 112;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_form_field {
    pub value_tag: u8,
    pub value: *mut c_void,
    pub touched: *mut c_void,
    pub error: *mut c_void,
    pub ref_: *mut c_void,
    pub submit: *mut c_void,
    pub data: *mut c_void,
    pub user: *mut c_void,
}

pub(super) const S_zgx_form_field: u32 = 32;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_form_part {
    pub name: H_zgx_str,
    pub value: H_zgx_str,
    pub is_file: bool,
}

pub(super) const S_zgx_form_part: u32 = 40;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_frames {
    pub start_ms: f64,
    pub times: *mut c_void,
    pub count: usize,
    pub long_frames: usize,
    pub duration_ms: f64,
    pub settled_ms: f64,
    pub blocked_ms: f64,
    pub capped: bool,
}

pub(super) const S_zgx_frames: u32 = 64;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_fx_about {
    pub kind: u32,
    pub bleed: f32,
    pub reach: f32,
    pub frost: f32,
    pub rate: f32,
    pub animated: bool,
    pub idle: bool,
    pub one_shot: bool,
}

pub(super) const S_zgx_fx_about: u32 = 24;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_fx_field {
    pub name: *mut c_void,
    pub name_len: usize,
    pub kind: u32,
    pub number: f32,
    pub rgba: u32,
    pub text: *mut c_void,
    pub text_len: usize,
}

pub(super) const S_zgx_fx_field: u32 = 40;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_gpu_frame {
    pub backend: u32,
    pub queue_family: u32,
    pub device: *mut c_void,
    pub queue: *mut c_void,
    pub texture: *mut c_void,
    pub instance: *mut c_void,
    pub physical_device: *mut c_void,
    pub get_instance_proc_addr: *mut c_void,
    pub format: u32,
    pub srgb_format: u32,
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    pub time: f64,
}

pub(super) const S_zgx_gpu_frame: u32 = 64;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_grid_column {
    pub id: H_zgx_str,
    pub title: H_zgx_str,
    pub width: f32,
    pub min_width: f32,
    pub flags: u32,
}

pub(super) const S_zgx_grid_column: u32 = 48;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_grid_size {
    pub columns: u16,
    pub rows: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}

pub(super) const S_zgx_grid_size: u32 = 8;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_hit {
    pub object: u64,
    pub point: [f32; 3],
    pub distance: f32,
}

pub(super) const S_zgx_hit: u32 = 24;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_item_windows {
    pub count: *mut c_void,
    pub keys: *mut c_void,
    pub options: *mut c_void,
    pub build: *mut c_void,
    pub closed: *mut c_void,
    pub data: *mut c_void,
    pub user: *mut c_void,
    pub free: *mut c_void,
}

pub(super) const S_zgx_item_windows: u32 = 32;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_key_binding {
    pub keys: H_zgx_str,
    pub when: H_zgx_str,
    pub code: H_zgx_str,
    pub action: u64,
    pub reserved: bool,
}

pub(super) const S_zgx_key_binding: u32 = 64;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_layer {
    pub axis: u16,
    pub option: u16,
    pub props: u32,
    pub props_len: u32,
    pub when: [u32; 4],
}

pub(super) const S_zgx_layer: u32 = 28;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_light {
    pub kind: u32,
    pub color: [f32; 3],
    pub ground: [f32; 3],
    pub intensity: f32,
    pub direction: [f32; 3],
    pub position: [f32; 3],
    pub range: f32,
}

pub(super) const S_zgx_light: u32 = 60;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_listener {
    pub position: [f32; 3],
    pub forward: [f32; 3],
    pub up: [f32; 3],
    pub velocity: [f32; 3],
}

pub(super) const S_zgx_listener: u32 = 48;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_material {
    pub color: [f32; 4],
    pub metallic: f32,
    pub roughness: f32,
    pub emissive: [f32; 3],
    pub unlit: bool,
    pub double_sided: bool,
}

pub(super) const S_zgx_material: u32 = 40;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_menu {
    pub label: H_zgx_str,
    pub entries: *mut c_void,
    pub entries_len: usize,
}

pub(super) const S_zgx_menu: u32 = 32;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_menu_entry {
    pub kind: u32,
    pub flags: u32,
    pub standard: u32,
    pub label: H_zgx_str,
    pub action: H_zgx_str,
    pub keys: H_zgx_str,
    pub submenu: H_zgx_menu,
}

pub(super) const S_zgx_menu_entry: u32 = 96;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_message_arg {
    pub name: H_zgx_str,
    pub tag: u8,
    pub a: u64,
    pub b: u64,
}

pub(super) const S_zgx_message_arg: u32 = 40;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_mixer_stats {
    pub voices: u64,
    pub stolen: u64,
    pub dropped: u64,
    pub late: u64,
    pub dry: u64,
    pub streams: u64,
    pub underruns: u64,
    pub starts: u64,
    pub stops: u64,
    pub frames: u64,
    pub latency: u64,
    pub block_asked: u64,
    pub block_heard: u64,
    pub play_heard: u64,
    pub play_asked: u64,
    pub start_micros: u64,
    pub losses: u64,
    pub failures: u64,
    pub peak: f32,
    pub running: bool,
}

pub(super) const S_zgx_mixer_stats: u32 = 152;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_node {
    pub kind: u16,
    pub flags: u16,
    pub props: u32,
    pub props_len: u32,
    pub kids: u32,
    pub kids_len: u32,
}

pub(super) const S_zgx_node: u32 = 20;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_paint {
    pub tag: u32,
    pub word: u32,
    pub brush: *mut c_void,
}

pub(super) const S_zgx_paint: u32 = 12;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_palette {
    pub ansi: [u32; 16],
    pub foreground: u32,
    pub background: u32,
    pub cursor: u32,
}

pub(super) const S_zgx_palette: u32 = 76;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_palette_command {
    pub id: H_zgx_str,
    pub title: H_zgx_str,
    pub detail: H_zgx_str,
    pub keys: H_zgx_str,
}

pub(super) const S_zgx_palette_command: u32 = 64;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_picker {
    pub title: H_zgx_str,
    pub directory: H_zgx_str,
    pub file_name: H_zgx_str,
    pub filters: *mut c_void,
    pub filters_len: usize,
    pub multiple: bool,
}

pub(super) const S_zgx_picker: u32 = 72;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_placement {
    pub offset: [f32; 2],
    pub rotation: f32,
    pub scale: [f32; 2],
    pub uv_set: u32,
    pub wrap: [u32; 2],
}

pub(super) const S_zgx_placement: u32 = 32;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_play {
    pub bus: *mut c_void,
    pub gain: f32,
    pub pan: f32,
    pub pitch: f32,
    pub gain_state: *mut c_void,
    pub pan_state: *mut c_void,
    pub pitch_state: *mut c_void,
    pub at_: f64,
    pub loop_start: f64,
    pub loop_end: f64,
    pub fade_in: f64,
    pub fade_curve: u32,
    pub law: u32,
    pub priority: i8,
    pub looping: bool,
    pub cutoff: f32,
    pub offset: f64,
    pub send_buses: [*mut c_void; 2],
    pub send_levels: [f32; 2],
}

pub(super) const S_zgx_play: u32 = 104;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_player_event {
    pub kind: u32,
    pub frame: u64,
    pub width: u32,
    pub height: u32,
    pub pixels: *mut c_void,
    pub pixels_len: usize,
    pub text: H_zgx_str,
}

pub(super) const S_zgx_player_event: u32 = 56;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_popup {
    pub rect: [f32; 4],
    pub kind: u32,
}

pub(super) const S_zgx_popup: u32 = 20;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_program_status {
    pub state: u32,
    pub progress: i32,
    pub child_blocked: bool,
    pub since_ms: u64,
    pub kind: H_zgx_str,
    pub app: H_zgx_str,
    pub title: H_zgx_str,
    pub msg: H_zgx_str,
}

pub(super) const S_zgx_program_status: u32 = 88;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_prop {
    pub prop: u16,
    pub tag: u8,
    pub slot: u8,
    pub word: u32,
    pub a: u64,
    pub b: u64,
    pub c: u64,
}

pub(super) const S_zgx_prop: u32 = 32;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_raw_anim {
    pub curve: u32,
    pub ms: f32,
    pub stiffness: f32,
    pub damping: f32,
    pub yoyo: u32,
    pub fps: f64,
    pub ease: *mut c_void,
    pub ease_len: usize,
    pub from: H_zgx_prop,
    pub to: H_zgx_prop,
}

pub(super) const S_zgx_raw_anim: u32 = 112;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_raw_spring_to {
    pub stiffness: f32,
    pub damping: f32,
    pub response: f32,
    pub bounce: f32,
    pub velocity: f64,
    pub from: f64,
    pub delay: f32,
    pub most: f32,
}

pub(super) const S_zgx_raw_spring_to: u32 = 40;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_recipe {
    pub layers: *mut c_void,
    pub layers_len: usize,
    pub props: *mut c_void,
    pub props_len: usize,
    pub options: [u16; 4],
}

pub(super) const S_zgx_recipe: u32 = 40;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_render {
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    pub x: f32,
    pub y: f32,
    pub format: u32,
    pub quality: u32,
    pub background: H_zgx_paint,
}

pub(super) const S_zgx_render: u32 = 40;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_render_options {
    pub output: H_zgx_str,
    pub script: H_zgx_str,
    pub composition: H_zgx_str,
    pub props: H_zgx_str,
    pub format: u32,
    pub scale: f32,
    pub fps: f64,
    pub ranged: bool,
    pub first: u64,
    pub last: u64,
    pub transparent: bool,
    pub quality: u32,
    pub samples: u32,
    pub shutter: f64,
    pub mute: bool,
    pub hold_timeout: f64,
    pub concurrency: u32,
    pub every_nth: u64,
}

pub(super) const S_zgx_render_options: u32 = 160;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_render_report {
    pub frames: u64,
    pub width: u32,
    pub height: u32,
    pub elapsed: f64,
    pub rate: f64,
}

pub(super) const S_zgx_render_report: u32 = 32;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_request {
    pub url: H_zgx_str,
    pub method: H_zgx_str,
    pub headers: *mut c_void,
    pub header_count: usize,
    pub body: H_zgx_str,
    pub has_body: bool,
    pub file: H_zgx_str,
    pub parts: *mut c_void,
    pub part_count: usize,
}

pub(super) const S_zgx_request: u32 = 104;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_response {
    pub status: u16,
    pub headers: *mut c_void,
    pub header_count: usize,
    pub body: H_zgx_str,
    pub error: H_zgx_str,
}

pub(super) const S_zgx_response: u32 = 48;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_scheme {
    pub scheme: H_zgx_str,
    pub f_: *mut c_void,
    pub data: *mut c_void,
    pub user: *mut c_void,
    pub free: *mut c_void,
}

pub(super) const S_zgx_scheme: u32 = 32;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_scheme_request {
    pub web_view: u64,
    pub url: H_zgx_str,
    pub main_document_url: H_zgx_str,
    pub method: H_zgx_str,
    pub headers: H_zgx_str,
    pub body: *mut c_void,
    pub body_len: usize,
}

pub(super) const S_zgx_scheme_request: u32 = 88;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_scrollbar_style {
    pub platform: i8,
    pub thickness: f32,
    pub active_thickness: f32,
    pub strip: f32,
    pub side: f32,
    pub ends: f32,
    pub inset: f32,
    pub min_thumb: f32,
    pub linger: f64,
    pub fade: f64,
    pub fade_in: i8,
    pub ease: u8,
    pub track: *mut c_void,
    pub hint: *mut c_void,
    pub active_color: i8,
    pub track_fill: i8,
    pub press_jumps: i8,
    pub linger_from_scroll: i8,
    pub focusable: i8,
    pub always_overlay: i8,
    pub accessible: i8,
}

pub(super) const S_zgx_scrollbar_style: u32 = 72;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_semantics {
    pub role: H_zgx_str,
    pub name: H_zgx_str,
    pub value: H_zgx_str,
    pub description: H_zgx_str,
    pub error: H_zgx_str,
    pub states: u32,
    pub level: u32,
    pub live: u32,
    pub numeric: f64,
}

pub(super) const S_zgx_semantics: u32 = 104;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_server_event {
    pub event: H_zgx_str,
    pub data: H_zgx_str,
    pub id: H_zgx_str,
    pub has_id: bool,
}

pub(super) const S_zgx_server_event: u32 = 56;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_session_event {
    pub kind: u32,
    pub text: H_zgx_str,
    pub body: H_zgx_str,
    pub code: i64,
    pub has_code: bool,
    pub progress: u32,
    pub value: i32,
    pub duration_ms: f64,
    pub request: *mut c_void,
}

pub(super) const S_zgx_session_event: u32 = 80;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_session_options {
    pub command: H_zgx_str,
    pub cwd: H_zgx_str,
    pub env: *mut c_void,
    pub env_len: usize,
    pub scrollback: usize,
}

pub(super) const S_zgx_session_options: u32 = 56;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_shader_image {
    pub name: *mut c_void,
    pub name_len: usize,
    pub bitmap: *mut c_void,
}

pub(super) const S_zgx_shader_image: u32 = 24;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_shader_pass {
    pub name: *mut c_void,
    pub name_len: usize,
    pub source: *mut c_void,
    pub source_len: usize,
    pub width: u32,
    pub height: u32,
    pub scale: f32,
    pub format: u32,
    pub steps: u32,
    pub feedback: bool,
    pub once: bool,
}

pub(super) const S_zgx_shader_pass: u32 = 56;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_shader_view {
    pub name: *mut c_void,
    pub name_len: usize,
    pub view: *mut c_void,
}

pub(super) const S_zgx_shader_view: u32 = 24;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_shape {
    pub kind: u32,
    pub size: [f32; 3],
    pub radius: f32,
    pub height: f32,
    pub tube: f32,
    pub segments: u32,
}

pub(super) const S_zgx_shape: u32 = 32;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_socket_options {
    pub url: H_zgx_str,
    pub protocols: *mut c_void,
    pub protocol_count: usize,
    pub reconnect: bool,
    pub min: f64,
    pub max: f64,
    pub factor: f64,
    pub jitter: f64,
    pub attempts: f64,
    pub max_buffered: f64,
}

pub(super) const S_zgx_socket_options: u32 = 88;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_spatial_placement {
    pub gain: f32,
    pub pan: f32,
    pub pitch: f32,
    pub cutoff: f32,
}

pub(super) const S_zgx_spatial_placement: u32 = 16;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_spring {
    pub from: f64,
    pub to: f64,
    pub stiffness: f64,
    pub damping: f64,
    pub mass: f64,
    pub velocity: f64,
    pub delay: f64,
    pub overshoot: bool,
}

pub(super) const S_zgx_spring: u32 = 64;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_stage_options {
    pub width: f32,
    pub height: f32,
    pub fps: f64,
    pub scale: f32,
    pub background: u32,
    pub fonts: *mut c_void,
    pub font_count: usize,
}

pub(super) const S_zgx_stage_options: u32 = 40;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_str {
    pub at_: *mut c_void,
    pub len: usize,
}

pub(super) const S_zgx_str: u32 = 16;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_stroke {
    pub width: f32,
    pub cap: u32,
    pub join: u32,
    pub draw: u32,
    pub dash: *mut c_void,
    pub dash_len: usize,
    pub dash_offset: f32,
    pub draw_from: f32,
    pub draw_to: f32,
}

pub(super) const S_zgx_stroke: u32 = 48;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_term_event {
    pub kind: u32,
    pub text: H_zgx_str,
    pub body: H_zgx_str,
    pub code: i64,
    pub has_code: bool,
    pub alive: bool,
    pub duration_ms: f64,
}

pub(super) const S_zgx_term_event: u32 = 64;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_term_options {
    pub command: H_zgx_str,
    pub cwd: H_zgx_str,
    pub env: *mut c_void,
    pub env_len: usize,
    pub font_size: f32,
}

pub(super) const S_zgx_term_options: u32 = 56;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_text_metrics {
    pub width: f32,
    pub unwrapped_width: f32,
    pub wrapped_height: f32,
    pub line_height: f32,
    pub revision: u64,
}

pub(super) const S_zgx_text_metrics: u32 = 24;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_text_style {
    pub size: f32,
    pub weight: f32,
    pub line_height: f32,
    pub letter_spacing: f32,
    pub width: f32,
    pub align: u32,
    pub baseline: u32,
    pub flags: u32,
    pub font: *mut c_void,
    pub font_len: usize,
    pub color: H_zgx_paint,
    pub transform: *mut c_void,
}

pub(super) const S_zgx_text_style: u32 = 64;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_theme_token {
    pub token: u32,
    pub expr: *mut c_void,
    pub len: usize,
}

pub(super) const S_zgx_theme_token: u32 = 16;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_ticks {
    pub output_fps: f64,
    pub per_frame: u32,
    pub samples: u32,
}

pub(super) const S_zgx_ticks: u32 = 16;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_toast_spec {
    pub title: H_zgx_str,
    pub body: H_zgx_str,
    pub kind: u32,
    pub duration_ms: f64,
    pub action_label: H_zgx_str,
    pub action: *mut c_void,
    pub data: *mut c_void,
    pub user: *mut c_void,
}

pub(super) const S_zgx_toast_spec: u32 = 80;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_token_shadow {
    pub x: f32,
    pub y: f32,
    pub blur: f32,
    pub spread: f32,
    pub color: u32,
}

pub(super) const S_zgx_token_shadow: u32 = 20;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_tooltip_timing {
    pub delay_ms: f64,
    pub reshow_within_ms: f64,
    pub reshow_delay_ms: f64,
    pub reshow_from_open: bool,
}

pub(super) const S_zgx_tooltip_timing: u32 = 32;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_transform {
    pub position: [f32; 3],
    pub rotation: [f32; 3],
    pub scale: [f32; 3],
    pub quaternion: [f32; 4],
    pub use_quaternion: bool,
}

pub(super) const S_zgx_transform: u32 = 56;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_transmission {
    pub factor: f32,
    pub ior: f32,
    pub thickness: f32,
    pub color: [f32; 3],
    pub distance: f32,
}

pub(super) const S_zgx_transmission: u32 = 28;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_tree {
    pub nodes: *mut c_void,
    pub nodes_len: usize,
    pub props: *mut c_void,
    pub props_len: usize,
    pub kids: *mut c_void,
    pub kids_len: usize,
}

pub(super) const S_zgx_tree: u32 = 48;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_tree_item {
    pub id: H_zgx_str,
    pub label: H_zgx_str,
    pub parent: bool,
}

pub(super) const S_zgx_tree_item: u32 = 40;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_triangles {
    pub positions: *mut c_void,
    pub positions_len: usize,
    pub indices: *mut c_void,
    pub indices_len: usize,
    pub normals: *mut c_void,
    pub normals_len: usize,
    pub colors: *mut c_void,
    pub colors_len: usize,
    pub face_normals: *mut c_void,
    pub face_normals_len: usize,
    pub face_colors: *mut c_void,
    pub face_colors_len: usize,
    pub uvs: *mut c_void,
    pub uvs_len: usize,
    pub flat: bool,
    pub second_uvs: *mut c_void,
    pub second_uvs_len: usize,
    pub joints: *mut c_void,
    pub joints_len: usize,
    pub weights: *mut c_void,
    pub weights_len: usize,
    pub morph_targets: usize,
    pub morph_positions: *mut c_void,
    pub morph_positions_len: usize,
    pub morph_normals: *mut c_void,
    pub morph_normals_len: usize,
}

pub(super) const S_zgx_triangles: u32 = 200;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_user_script {
    pub source: H_zgx_str,
    pub main_frame_only: bool,
}

pub(super) const S_zgx_user_script: u32 = 24;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_video_clock {
    pub frame: *mut c_void,
    pub offset: f64,
    pub duration: f64,
    pub fps: f64,
}

pub(super) const S_zgx_video_clock: u32 = 32;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_video_composition {
    pub width: f32,
    pub height: f32,
    pub fps: f64,
    pub duration: u64,
}

pub(super) const S_zgx_video_composition: u32 = 24;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_web_event {
    pub kind: u32,
    pub url: H_zgx_str,
    pub text: H_zgx_str,
    pub origin: H_zgx_str,
    pub main_frame: bool,
}

pub(super) const S_zgx_web_event: u32 = 64;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_web_options {
    pub profile: H_zgx_str,
    pub user_agent: H_zgx_str,
    pub transparent: bool,
    pub favicons: bool,
    pub inspectable: u8,
    pub messages: u8,
    pub new_windows: u8,
    pub accelerated: u8,
    pub engine: u32,
    pub scripts: *mut c_void,
    pub script_count: usize,
    pub schemes: *mut c_void,
    pub scheme_count: usize,
}

pub(super) const S_zgx_web_options: u32 = 72;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_window {
    pub title: *mut c_void,
    pub title_len: usize,
    pub width: f64,
    pub height: f64,
}

pub(super) const S_zgx_window: u32 = 32;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_window_info {
    pub display: i32,
    pub corner_radius: f64,
    pub global_position: bool,
    pub placement: bool,
    pub interactive_drag: bool,
    pub native_fullscreen: bool,
    pub blur_behind: bool,
    pub popup_blur_behind: bool,
    pub blur_pass: u16,
    pub blur_lift: u8,
}

pub(super) const S_zgx_window_info: u32 = 32;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct H_zgx_window_options {
    pub title: H_zgx_str,
    pub width: f64,
    pub height: f64,
    pub min_width: f64,
    pub min_height: f64,
    pub max_width: f64,
    pub max_height: f64,
    pub x: i32,
    pub y: i32,
    pub under_x: f64,
    pub under_y: f64,
    pub max_frame_rate: f64,
    pub caption_height: f64,
    pub frame_autosave: H_zgx_str,
    pub tabbing_id: H_zgx_str,
    pub display: i32,
    pub display_name: H_zgx_str,
    pub flags: u32,
    pub titlebar: u32,
    pub glass: u32,
    pub tabbing: u32,
    pub visible: *mut c_void,
}

pub(super) const S_zgx_window_options: u32 = 184;

pub(super) const O_zgx_prop: [u32; 7] = [0, 2, 3, 4, 8, 16, 24];

pub(super) const O_zgx_anime_value: [u32; 7] = [0, 8, 16, 24, 32, 36, 40];

pub(super) const O_zgx_message_arg: [u32; 4] = [0, 16, 24, 32];

pub(super) mod ffi {
    use super::*;
    unsafe extern "C" {
        pub fn zgx_abi() -> u32;
        pub fn zgx_view_build(tree: *mut c_void) -> *mut c_void;
        pub fn zgx_view_free(view: *mut c_void);
        pub fn zgx_fn_resolver(resolve: *mut c_void) -> bool;
        pub fn zgx_state_int_new(runtime: *mut c_void, value: i64) -> *mut c_void;
        pub fn zgx_state_int_get(state: *mut c_void) -> i64;
        pub fn zgx_state_int_set(state: *mut c_void, value: i64);
        pub fn zgx_state_int_release(state: *mut c_void);
        pub fn zgx_state_num_new(runtime: *mut c_void, value: f64) -> *mut c_void;
        pub fn zgx_state_num_get(state: *mut c_void) -> f64;
        pub fn zgx_state_num_set(state: *mut c_void, value: f64);
        pub fn zgx_state_num_release(state: *mut c_void);
        pub fn zgx_state_f32_new(runtime: *mut c_void, value: f32) -> *mut c_void;
        pub fn zgx_state_f32_get(state: *mut c_void) -> f32;
        pub fn zgx_state_f32_set(state: *mut c_void, value: f32);
        pub fn zgx_state_f32_release(state: *mut c_void);
        pub fn zgx_state_bool_new(runtime: *mut c_void, value: bool) -> *mut c_void;
        pub fn zgx_state_bool_get(state: *mut c_void) -> bool;
        pub fn zgx_state_bool_set(state: *mut c_void, value: bool);
        pub fn zgx_state_bool_release(state: *mut c_void);
        pub fn zgx_state_str_new(runtime: *mut c_void, text: *mut c_void, len: usize) -> *mut c_void;
        pub fn zgx_state_str_get(state: *mut c_void, out: *mut c_void, cap: usize) -> usize;
        pub fn zgx_state_str_set(state: *mut c_void, text: *mut c_void, len: usize);
        pub fn zgx_state_str_release(state: *mut c_void);
        pub fn zgx_computed_int_new(runtime: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        pub fn zgx_computed_num_new(runtime: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        pub fn zgx_computed_bool_new(runtime: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        pub fn zgx_computed_str_new(runtime: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        pub fn zgx_computed_release(state: *mut c_void);
        pub fn zgx_debounced_int(runtime: *mut c_void, source: *mut c_void, ms: f64, every: bool) -> *mut c_void;
        pub fn zgx_debounced_num(runtime: *mut c_void, source: *mut c_void, ms: f64, every: bool) -> *mut c_void;
        pub fn zgx_debounced_bool(runtime: *mut c_void, source: *mut c_void, ms: f64, every: bool) -> *mut c_void;
        pub fn zgx_debounced_str(runtime: *mut c_void, source: *mut c_void, ms: f64, every: bool) -> *mut c_void;
        pub fn zgx_recipe_new(recipe: *mut c_void) -> *mut c_void;
        pub fn zgx_recipe_release(recipe: *mut c_void);
        pub fn zgx_token(name: *mut c_void, len: usize) -> u32;
        pub fn zgx_theme_declare(runtime: *mut c_void, token: u32, expr: *mut c_void, len: usize) -> bool;
        pub fn zgx_theme_load(runtime: *mut c_void, path: *mut c_void, len: usize) -> bool;
        pub fn zgx_theme_set(runtime: *mut c_void, name: *mut c_void, len: usize) -> bool;
        pub fn zgx_app_run(window: *mut c_void, setup: *mut c_void, data: *mut c_void) -> i32;
        pub fn zgx_app_runtime(app: *mut c_void) -> *mut c_void;
        pub fn zgx_app_render(app: *mut c_void, view: *mut c_void);
        pub fn zgx_owner_new(runtime: *mut c_void, name: *mut c_void, len: usize) -> u64;
        pub fn zgx_contribute(runtime: *mut c_void, owner: u64, target: *mut c_void, len: usize, place: u32, priority: i32, build: *mut c_void, data: *mut c_void, user: *mut c_void, free: *mut c_void) -> i32;
        pub fn zgx_filter_text(runtime: *mut c_void, owner: u64, target: *mut c_void, len: usize, prop: *mut c_void, prop_len: usize, priority: i32, f_: *mut c_void, data: *mut c_void, user: *mut c_void, free: *mut c_void) -> i32;
        pub fn zgx_filter_bool(runtime: *mut c_void, owner: u64, target: *mut c_void, len: usize, prop: *mut c_void, prop_len: usize, priority: i32, f_: *mut c_void, data: *mut c_void, user: *mut c_void, free: *mut c_void) -> i32;
        pub fn zgx_filter_number(runtime: *mut c_void, owner: u64, target: *mut c_void, len: usize, prop: *mut c_void, prop_len: usize, priority: i32, f_: *mut c_void, data: *mut c_void, user: *mut c_void, free: *mut c_void) -> i32;
        pub fn zgx_filter_handler(runtime: *mut c_void, owner: u64, target: *mut c_void, len: usize, prop: *mut c_void, prop_len: usize, priority: i32, f_: *mut c_void, data: *mut c_void, user: *mut c_void, free: *mut c_void) -> i32;
        pub fn zgx_text_out_set(out: *mut c_void, text: *mut c_void, len: usize);
        pub fn zgx_filter_items(runtime: *mut c_void, owner: u64, target: *mut c_void, len: usize, priority: i32, f_: *mut c_void, data: *mut c_void, user: *mut c_void, free: *mut c_void) -> i32;
        pub fn zgx_items_out_set(out: *mut c_void, words: *mut c_void, n_: usize);
        pub fn zgx_retract(runtime: *mut c_void, owner: u64) -> i32;
        pub fn zgx_post(f_: *mut c_void, data: *mut c_void, user: *mut c_void, free: *mut c_void);
        pub fn zgx_headless_new(width: f32, height: f32) -> *mut c_void;
        pub fn zgx_headless_runtime(headless: *mut c_void) -> *mut c_void;
        pub fn zgx_headless_mount(headless: *mut c_void, view: *mut c_void);
        pub fn zgx_headless_frame(headless: *mut c_void);
        pub fn zgx_headless_wait(headless: *mut c_void, ms: f64);
        pub fn zgx_headless_frames(headless: *mut c_void, hz: f64);
        pub fn zgx_headless_has_text(headless: *mut c_void, text: *mut c_void, len: usize) -> bool;
        pub fn zgx_headless_click_text(headless: *mut c_void, text: *mut c_void, len: usize) -> bool;
        pub fn zgx_headless_click_button(headless: *mut c_void, text: *mut c_void, len: usize, button: u32) -> bool;
        pub fn zgx_headless_hover_text(headless: *mut c_void, text: *mut c_void, len: usize) -> bool;
        pub fn zgx_headless_wheel_text(headless: *mut c_void, text: *mut c_void, len: usize, dx: f32, dy: f32) -> bool;
        pub fn zgx_headless_system(headless: *mut c_void, prefers: u32, held: u32);
        pub fn zgx_headless_paste(headless: *mut c_void) -> bool;
        pub fn zgx_headless_key(headless: *mut c_void, name: *mut c_void, len: usize, held: u32) -> bool;
        pub fn zgx_headless_swipe_text(headless: *mut c_void, text: *mut c_void, len: usize, forward: bool) -> bool;
        pub fn zgx_headless_drag_text(headless: *mut c_void, from: *mut c_void, from_len: usize, to: *mut c_void, to_len: usize) -> bool;
        pub fn zgx_headless_drag_out(headless: *mut c_void, from: *mut c_void, from_len: usize, x: f32, y: f32) -> bool;
        pub fn zgx_headless_bounds(headless: *mut c_void, text: *mut c_void, len: usize, up: u32, out: *mut c_void) -> bool;
        pub fn zgx_headless_scrollbar(headless: *mut c_void, out: *mut c_void) -> bool;
        pub fn zgx_headless_semantics(headless: *mut c_void, text: *mut c_void, len: usize, up: u32, out: *mut c_void) -> bool;
        pub fn zgx_headless_semantics_ref(headless: *mut c_void, r_: *mut c_void, out: *mut c_void) -> bool;
        pub fn zgx_headless_type(headless: *mut c_void, text: *mut c_void, len: usize) -> bool;
        pub fn zgx_headless_free(headless: *mut c_void);
        pub fn zgx_anim(raw: *mut c_void, why: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        pub fn zgx_eased(tag: u8, state: *mut c_void, spec: *mut c_void, why: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        pub fn zgx_spring_to(state: *mut c_void, target: f64, params: *mut c_void, done: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        pub fn zgx_spring_stop(run: *mut c_void) -> f64;
        pub fn zgx_anime_table_new() -> *mut c_void;
        pub fn zgx_anime_table_free(table: *mut c_void);
        pub fn zgx_anime_put(table: *mut c_void, key_: *mut c_void, key_len: usize, value: *mut c_void);
        pub fn zgx_anime_ready() -> bool;
        pub fn zgx_animate(targets: *mut c_void, len: usize, params: *mut c_void, why: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        pub fn zgx_anime_set(targets: *mut c_void, len: usize, props: *mut c_void, why: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_animate_states(states: *mut c_void, count: usize, fields: bool, params: *mut c_void, why: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        pub fn zgx_anime_set_states(states: *mut c_void, count: usize, fields: bool, props: *mut c_void, why: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_animation_do(animation: *mut c_void, op: u32, arg: f64) -> f64;
        pub fn zgx_animation_then(animation: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void);
        pub fn zgx_animation_release(animation: *mut c_void);
        pub fn zgx_anime_animatable(targets: *mut c_void, len: usize, params: *mut c_void, why: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        pub fn zgx_animatable_to(animatable: *mut c_void, name: *mut c_void, len: usize, value: *mut c_void, duration: f64, ease: *mut c_void, ease_len: usize, why: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_animatable_get(animatable: *mut c_void, name: *mut c_void, len: usize, num: *mut c_void, text: *mut c_void, data: *mut c_void, user: *mut c_void) -> u32;
        pub fn zgx_animatable_stop(animatable: *mut c_void, revert: bool);
        pub fn zgx_animatable_release(animatable: *mut c_void);
        pub fn zgx_anime_scope(defaults: *mut c_void) -> *mut c_void;
        pub fn zgx_scope_add(scope: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_scope_revert(scope: *mut c_void);
        pub fn zgx_scope_release(scope: *mut c_void);
        pub fn zgx_anime_spring(bounce: f64, duration: f64, out: *mut c_void);
        pub fn zgx_anime_timeline(params: *mut c_void, why: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        pub fn zgx_anime_timer(params: *mut c_void, why: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        pub fn zgx_timeline_add(timeline: *mut c_void, targets: *mut c_void, len: usize, params: *mut c_void, at_: *mut c_void, set: bool, why: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_timeline_add_states(timeline: *mut c_void, states: *mut c_void, count: usize, fields: bool, params: *mut c_void, at_: *mut c_void, set: bool, why: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_timeline_call(timeline: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void, at_: *mut c_void) -> bool;
        pub fn zgx_timeline_label(timeline: *mut c_void, name: *mut c_void, len: usize, at_: *mut c_void) -> bool;
        pub fn zgx_timeline_sync(timeline: *mut c_void, animation: *mut c_void, at_: *mut c_void) -> bool;
        pub fn zgx_timeline_remove(timeline: *mut c_void, targets: *mut c_void, len: usize) -> bool;
        pub fn zgx_animation_label(animation: *mut c_void, name: *mut c_void, len: usize) -> f64;
        pub fn zgx_anime_engine(op: u32, arg: f64) -> f64;
        pub fn zgx_anime_get(targets: *mut c_void, len: usize, property: *mut c_void, prop_len: usize, num: *mut c_void, text: *mut c_void, data: *mut c_void, user: *mut c_void) -> u32;
        pub fn zgx_anime_remove(targets: *mut c_void, len: usize) -> bool;
        pub fn zgx_anime_clean(targets: *mut c_void, len: usize, animation: *mut c_void, props: *mut c_void, lens: *mut c_void, count: usize) -> bool;
        pub fn zgx_anime_draggable(target: *mut c_void, len: usize, params: *mut c_void, why: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        pub fn zgx_draggable_do(draggable: *mut c_void, op: u32, arg: f64) -> f64;
        pub fn zgx_draggable_release(draggable: *mut c_void);
        pub fn zgx_motion_path_new(d: *mut c_void, len: usize, why: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        pub fn zgx_motion_path_length(path: *mut c_void) -> f64;
        pub fn zgx_motion_path_release(path: *mut c_void);
        pub fn zgx_days_in_month(year: i32, month: u8) -> u8;
        pub fn zgx_is_leap_year(year: i32) -> bool;
        pub fn zgx_local_seconds() -> i64;
        pub fn zgx_utc_offset() -> i32;
        pub fn zgx_fuzzy_score(query: *mut c_void, query_len: usize, candidate: *mut c_void, candidate_len: usize, score: *mut c_void) -> bool;
        pub fn zgx_editor_step(ref_: *mut c_void, which: u32) -> bool;
        pub fn zgx_editor_scroll_to_line(ref_: *mut c_void, line: u64, align: u32) -> bool;
        pub fn zgx_editor_offset_at(ref_: *mut c_void, x: f32, y: f32, out: *mut c_void) -> bool;
        pub fn zgx_editor_insert_atom(ref_: *mut c_void, label: *mut c_void, label_len: usize, atom: *mut c_void, key_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_editor_atoms(ref_: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_area_containers();
        pub fn zgx_scrollbar_style_new(style: *mut c_void) -> *mut c_void;
        pub fn zgx_scrollbar_style_release(style: *mut c_void);
        pub fn zgx_theme_new(name: *mut c_void, len: usize, tokens: *mut c_void, count: usize, fixed_text_size: bool) -> *mut c_void;
        pub fn zgx_theme_release(theme: *mut c_void);
        pub fn zgx_focus_hold_new() -> *mut c_void;
        pub fn zgx_focus_hold_take(hold: *mut c_void);
        pub fn zgx_focus_hold_forget(hold: *mut c_void);
        pub fn zgx_focus_hold_free(hold: *mut c_void);
        pub fn zgx_combo_item(out: *mut c_void, value: H_zgx_str, label: H_zgx_str, detail: H_zgx_str, has_detail: bool);
        pub fn zgx_tab_label(out: *mut c_void, label: H_zgx_str, closable: bool);
        pub fn zgx_select_option(out: *mut c_void, value: H_zgx_str, label: H_zgx_str, disabled: bool);
        pub fn zgx_area_controls();
        pub fn zgx_area_editing();
        pub fn zgx_state_text_new(runtime: *mut c_void, text: *mut c_void, len: usize) -> *mut c_void;
        pub fn zgx_state_text_get(state: *mut c_void, out: *mut c_void, cap: usize) -> usize;
        pub fn zgx_state_text_set(state: *mut c_void, text: *mut c_void, len: usize);
        pub fn zgx_state_text_append(state: *mut c_void, text: *mut c_void, len: usize);
        pub fn zgx_state_text_release(state: *mut c_void);
        pub fn zgx_term_new(runtime: *mut c_void, options: *mut c_void) -> *mut c_void;
        pub fn zgx_term_release(term: *mut c_void);
        pub fn zgx_term_terminal(term: *mut c_void) -> *mut c_void;
        pub fn zgx_term_id(term: *mut c_void) -> u64;
        pub fn zgx_term_on_event(term: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void, free: *mut c_void);
        pub fn zgx_term_tell(term: *mut c_void, event: *mut c_void);
        pub fn zgx_term_on_clipboard_read(term: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void, free: *mut c_void);
        pub fn zgx_term_clipboard_answer(request: *mut c_void, allow: bool);
        pub fn zgx_term_text(term: *mut c_void, which: u32, f_: *mut c_void, data: *mut c_void, user: *mut c_void);
        pub fn zgx_term_num(term: *mut c_void, which: u32) -> f64;
        pub fn zgx_term_status(term: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_term_pointer(term: *mut c_void, out: *mut c_void) -> bool;
        pub fn zgx_term_do(term: *mut c_void, what: u32);
        pub fn zgx_term_send(term: *mut c_void, how: u32, text: *mut c_void, len: usize);
        pub fn zgx_term_needs_confirm(term: *mut c_void) -> bool;
        pub fn zgx_term_snapshot(term: *mut c_void, max_width: u32, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_term_resolve_processes(f_: *mut c_void, data: *mut c_void, user: *mut c_void, free: *mut c_void);
        pub fn zgx_term_processes_pushed(pushed: bool);
        pub fn zgx_term_processes_changed();
        pub fn zgx_web_new(runtime: *mut c_void, options: *mut c_void) -> *mut c_void;
        pub fn zgx_web_release(web: *mut c_void);
        pub fn zgx_web_view(web: *mut c_void) -> *mut c_void;
        pub fn zgx_web_id(web: *mut c_void) -> u64;
        pub fn zgx_web_on_event(web: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void, free: *mut c_void);
        pub fn zgx_web_tell(web: *mut c_void, event: *mut c_void);
        pub fn zgx_web_text(web: *mut c_void, which: u32, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_web_num(web: *mut c_void, which: u32) -> f64;
        pub fn zgx_web_pointer(web: *mut c_void, out: *mut c_void) -> bool;
        pub fn zgx_web_favicon(web: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_web_do(web: *mut c_void, what: u32) -> bool;
        pub fn zgx_web_send(web: *mut c_void, how: u32, text: H_zgx_str, base: H_zgx_str);
        pub fn zgx_web_zoom(web: *mut c_void, zoom: f64);
        pub fn zgx_web_eval(web: *mut c_void, js: H_zgx_str, f_: *mut c_void, data: *mut c_void, user: *mut c_void, free: *mut c_void);
        pub fn zgx_web_clear_site_data(web: *mut c_void, url: H_zgx_str, f_: *mut c_void, data: *mut c_void, user: *mut c_void, free: *mut c_void);
        pub fn zgx_web_snapshot(web: *mut c_void, full_page: bool, f_: *mut c_void, data: *mut c_void, user: *mut c_void, free: *mut c_void);
        pub fn zgx_web_on_download(web: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void, free: *mut c_void);
        pub fn zgx_web_download_save(request: *mut c_void, path: H_zgx_str, f_: *mut c_void, data: *mut c_void, user: *mut c_void, free: *mut c_void);
        pub fn zgx_web_download_cancel(request: *mut c_void);
        pub fn zgx_scheme_respond(responder: *mut c_void, status: u16, headers: H_zgx_str, body: *mut c_void, len: usize);
        pub fn zgx_scheme_fail(responder: *mut c_void);
        pub fn zgx_web_go_to_history(web: *mut c_void, n_: i32);
        pub fn zgx_web_history(web: *mut c_void, forward: bool, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> usize;
        pub fn zgx_web_find(web: *mut c_void, text: H_zgx_str, backwards: bool, case_sensitive: bool, f_: *mut c_void, data: *mut c_void, user: *mut c_void, free: *mut c_void);
        pub fn zgx_web_navigation_policy(web: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void, free: *mut c_void);
        pub fn zgx_session_spawn(options: *mut c_void, size: *mut c_void, wake: *mut c_void, data: *mut c_void, user: *mut c_void, free: *mut c_void, error: *mut c_void, error_data: *mut c_void) -> *mut c_void;
        pub fn zgx_session_release(session: *mut c_void);
        pub fn zgx_session_write(session: *mut c_void, bytes: *mut c_void, len: usize);
        pub fn zgx_session_resize(session: *mut c_void, size: *mut c_void);
        pub fn zgx_session_size(session: *mut c_void, out: *mut c_void);
        pub fn zgx_session_set_palette(session: *mut c_void, palette: *mut c_void);
        pub fn zgx_session_events(session: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void);
        pub fn zgx_session_answer_clipboard(session: *mut c_void, request: *mut c_void, allow: bool, text: H_zgx_str);
        pub fn zgx_session_num(session: *mut c_void, which: u32) -> f64;
        pub fn zgx_session_screen(session: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void);
        pub fn zgx_process_name(pid: u32, f_: *mut c_void, data: *mut c_void, user: *mut c_void);
        pub fn zgx_audio_offline(runtime: *mut c_void, config: *mut c_void) -> bool;
        pub fn zgx_audio_render(out: *mut c_void, len: usize) -> bool;
        pub fn zgx_audio_pulled(runtime: *mut c_void, config: *mut c_void, wake: *mut c_void, data: *mut c_void, user: *mut c_void, free: *mut c_void) -> *mut c_void;
        pub fn zgx_audio_pull_fill(pull: *mut c_void, out: *mut c_void, len: usize) -> bool;
        pub fn zgx_audio_pull_release(pull: *mut c_void);
        pub fn zgx_audio_pull_running(pull: *mut c_void) -> bool;
        pub fn zgx_audio_pull_set_rate(pull: *mut c_void, rate: u32);
        pub fn zgx_audio_end();
        pub fn zgx_audio_update();
        pub fn zgx_audio_now() -> f64;
        pub fn zgx_audio_prewarm();
        pub fn zgx_audio_ui_sounds_enabled() -> bool;
        pub fn zgx_audio_set_ui_sounds(enabled: bool) -> bool;
        pub fn zgx_audio_rate() -> u32;
        pub fn zgx_audio_block_times(out: *mut c_void, room: usize) -> usize;
        pub fn zgx_audio_stats(out: *mut c_void);
        pub fn zgx_audio_device_error(f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_sound_load(runtime: *mut c_void, path: *mut c_void, len: usize, preload: bool) -> *mut c_void;
        pub fn zgx_sound_load_bytes(runtime: *mut c_void, at_: *mut c_void, len: usize) -> *mut c_void;
        pub fn zgx_sound_from_samples(runtime: *mut c_void, samples: *mut c_void, len: usize, channels: u32, rate: u32) -> *mut c_void;
        pub fn zgx_sound_release(sound: *mut c_void);
        pub fn zgx_sound_ready(sound: *mut c_void) -> bool;
        pub fn zgx_sound_duration(sound: *mut c_void) -> f64;
        pub fn zgx_sound_format(sound: *mut c_void, out: *mut c_void) -> bool;
        pub fn zgx_sound_error(sound: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_sound_level(gain: f32, pitch: f32) -> *mut c_void;
        pub fn zgx_sound_activate(sound: *mut c_void, level: *mut c_void);
        pub fn zgx_audio_play(sound: *mut c_void, play: *mut c_void) -> *mut c_void;
        pub fn zgx_audio_music(path: *mut c_void, len: usize, play: *mut c_void) -> *mut c_void;
        pub fn zgx_voice_release(voice: *mut c_void);
        pub fn zgx_voice_playing(voice: *mut c_void) -> bool;
        pub fn zgx_voice_id(voice: *mut c_void) -> u64;
        pub fn zgx_voice_at(voice: *mut c_void, seconds: f64);
        pub fn zgx_voice_stop(voice: *mut c_void, seconds: f64);
        pub fn zgx_voice_fade(voice: *mut c_void, gain: f32, seconds: f64, curve: u32);
        pub fn zgx_voice_set(voice: *mut c_void, which: u32, value: f32, state: *mut c_void);
        pub fn zgx_voice_send(voice: *mut c_void, bus: *mut c_void, level: f32, seconds: f64);
        pub fn zgx_voice_crossfade(voice: *mut c_void, to: *mut c_void, seconds: f64, gain: f32);
        pub fn zgx_audio_bus(name: *mut c_void, len: usize) -> *mut c_void;
        pub fn zgx_audio_add_bus(name: *mut c_void, name_len: usize, parent: *mut c_void, parent_len: usize) -> *mut c_void;
        pub fn zgx_bus_release(bus: *mut c_void);
        pub fn zgx_bus_name(bus: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void);
        pub fn zgx_bus_at(bus: *mut c_void, seconds: f64);
        pub fn zgx_bus_set(bus: *mut c_void, which: u32, value: f32, state: *mut c_void);
        pub fn zgx_bus_fade(bus: *mut c_void, gain: f32, seconds: f64, curve: u32);
        pub fn zgx_bus_level(bus: *mut c_void, out: *mut c_void);
        pub fn zgx_bus_add_effect(bus: *mut c_void, effect: *mut c_void) -> *mut c_void;
        pub fn zgx_bus_duck(bus: *mut c_void, side: *mut c_void, values: *mut c_void, states: *mut c_void) -> *mut c_void;
        pub fn zgx_bus_add_custom_effect(bus: *mut c_void, effect: *mut c_void) -> *mut c_void;
        pub fn zgx_audio_effect_release(effect: *mut c_void);
        pub fn zgx_audio_effect_at(effect: *mut c_void, seconds: f64);
        pub fn zgx_audio_effect_set(effect: *mut c_void, name: *mut c_void, len: usize, value: f32, state: *mut c_void) -> bool;
        pub fn zgx_audio_effect_fade(effect: *mut c_void, name: *mut c_void, len: usize, value: f32, seconds: f64, curve: u32) -> bool;
        pub fn zgx_audio_effect_remove(effect: *mut c_void);
        pub fn zgx_effect_context_value(context: *mut c_void, index: usize) -> f32;
        pub fn zgx_effect_context_value_at(context: *mut c_void, index: usize, frame: usize) -> f32;
        pub fn zgx_effect_context_block(context: *mut c_void, out: *mut c_void);
        pub fn zgx_effect_context_side_chain(context: *mut c_void) -> f32;
        pub fn zgx_hrtf_set_new(rate: u32, directions: *mut c_void, count: usize, left: *mut c_void, right: *mut c_void, taps: usize, error: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        pub fn zgx_hrtf_set_release(set: *mut c_void);
        pub fn zgx_bus_add_binaural(bus: *mut c_void, set: *mut c_void, values: *mut c_void, states: *mut c_void) -> *mut c_void;
        pub fn zgx_wav_write(path: *mut c_void, path_len: usize, samples: *mut c_void, len: usize, channels: u32, rate: u32, encoding: u32, error: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_wav_read(at_: *mut c_void, len: usize, f_: *mut c_void, error: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_spatial_place(e_: *mut c_void, position: *mut c_void, velocity: *mut c_void, l_: *mut c_void, out: *mut c_void);
        pub fn zgx_spatial_update(voice: *mut c_void, air: *mut c_void, e_: *mut c_void, position: *mut c_void, velocity: *mut c_void, l_: *mut c_void, until_next: f64, out: *mut c_void) -> bool;
        pub fn zgx_spatial_falloff(f_: *mut c_void, distance: f32) -> f32;
        pub fn zgx_spatial_cone(c: *mut c_void, facing: *mut c_void, to_listener: *mut c_void) -> f32;
        pub fn zgx_spatial_air_cutoff(distance: f32) -> f32;
        pub fn zgx_spatial_doppler(emitter: *mut c_void, emitter_velocity: *mut c_void, listener: *mut c_void, listener_velocity: *mut c_void, factor: f32) -> f32;
        pub fn zgx_spatial_equal_power(pan: f32, out: *mut c_void);
        pub fn zgx_spatial_vbap(speakers: *mut c_void, azimuth: f32, gains: *mut c_void, len: usize);
        pub fn zgx_spatial_pan(l_: *mut c_void, point: *mut c_void) -> f32;
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_new() -> *mut c_void;
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_release(scene: *mut c_void);
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_background(scene: *mut c_void, rgba: u32, on: bool);
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_look(scene: *mut c_void, shadows: bool, tone_mapping: u32, exposure: f32, samples: u32);
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_exposure(scene: *mut c_void, stops: f32);
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_set_camera(scene: *mut c_void, camera: *mut c_void);
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_camera(scene: *mut c_void, out: *mut c_void);
        #[cfg(feature = "scene3d")]
        pub fn zgx_camera_matrices(camera: *mut c_void, aspect: f32, view: *mut c_void, projection: *mut c_void);
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_add(scene: *mut c_void, shape: *mut c_void, material: *mut c_void, parent: u64, transform: *mut c_void) -> u64;
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_add_triangles(scene: *mut c_void, triangles: *mut c_void, material: *mut c_void, parent: u64, transform: *mut c_void, error: *mut c_void, data: *mut c_void, user: *mut c_void) -> u64;
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_remove(scene: *mut c_void, object: u64);
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_set_transform(scene: *mut c_void, object: u64, transform: *mut c_void);
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_set_material(scene: *mut c_void, object: u64, material: *mut c_void);
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_set_visible(scene: *mut c_void, object: u64, visible: bool);
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_parent(scene: *mut c_void, object: u64) -> u64;
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_object(scene: *mut c_void, object: u64, transform: *mut c_void, material: *mut c_void, visible: *mut c_void) -> bool;
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_set_parent(scene: *mut c_void, object: u64, parent: u64);
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_world_matrix(scene: *mut c_void, object: u64, out: *mut c_void) -> bool;
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_set_skin(scene: *mut c_void, object: u64, joints: *mut c_void, inverse_binds: *mut c_void, len: usize) -> bool;
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_set_double_sided(scene: *mut c_void, object: u64, on: bool);
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_set_alpha_cutoff(scene: *mut c_void, object: u64, cutoff: f32);
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_set_morph_weights(scene: *mut c_void, object: u64, weights: *mut c_void, len: usize);
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_set_transmission(scene: *mut c_void, object: u64, t: *mut c_void);
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_set_clearcoat(scene: *mut c_void, object: u64, factor: f32, roughness: f32);
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_set_specular(scene: *mut c_void, object: u64, factor: f32, color: *mut c_void, ior: f32);
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_transmission(scene: *mut c_void, object: u64, out: *mut c_void) -> bool;
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_clearcoat(scene: *mut c_void, object: u64, out: *mut c_void) -> bool;
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_specular(scene: *mut c_void, object: u64, out: *mut c_void) -> bool;
        #[cfg(feature = "scene3d")]
        pub fn zgx_texture_decode(at_: *mut c_void, len: usize, error: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        #[cfg(feature = "scene3d")]
        pub fn zgx_texture_release(texture: *mut c_void);
        #[cfg(feature = "scene3d")]
        pub fn zgx_texture_size(texture: *mut c_void, out: *mut c_void);
        #[cfg(feature = "scene3d")]
        pub fn zgx_texture_from_pixels(width: u32, height: u32, pixels: *mut c_void, len: usize, error: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_set_map(scene: *mut c_void, object: u64, map: u32, texture: *mut c_void, placement: *mut c_void);
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_map(scene: *mut c_void, object: u64, map: u32, placement: *mut c_void) -> *mut c_void;
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_add_light(scene: *mut c_void, light: *mut c_void) -> u64;
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_set_light(scene: *mut c_void, id: u64, light: *mut c_void);
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_remove_light(scene: *mut c_void, id: u64);
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_set_light_parent(scene: *mut c_void, light: u64, parent: u64);
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_set_spot(scene: *mut c_void, light: u64, direction: *mut c_void, inner: f32, outer: f32);
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_pick(scene: *mut c_void, x: f32, y: f32, width: f32, height: f32, out: *mut c_void) -> bool;
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_update();
        #[cfg(feature = "scene3d")]
        pub fn zgx_environment_studio() -> *mut c_void;
        #[cfg(feature = "scene3d")]
        pub fn zgx_environment_load(path: *mut c_void, len: usize) -> *mut c_void;
        #[cfg(feature = "scene3d")]
        pub fn zgx_environment_from_hdr(at_: *mut c_void, len: usize) -> *mut c_void;
        #[cfg(feature = "scene3d")]
        pub fn zgx_environment_from_equirect(width: u32, height: u32, rgb: *mut c_void, len: usize) -> *mut c_void;
        #[cfg(feature = "scene3d")]
        pub fn zgx_environment_from_cube(side: u32, faces: *mut c_void, len: usize) -> *mut c_void;
        #[cfg(feature = "scene3d")]
        pub fn zgx_environment_ready(env: *mut c_void) -> bool;
        #[cfg(feature = "scene3d")]
        pub fn zgx_environment_error(env: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        #[cfg(feature = "scene3d")]
        pub fn zgx_environment_release(env: *mut c_void);
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_set_environment(scene: *mut c_void, env: *mut c_void, intensity: f32, degrees: f32);
        #[cfg(feature = "scene3d")]
        pub fn zgx_model_load(path: *mut c_void, len: usize) -> *mut c_void;
        #[cfg(feature = "scene3d")]
        pub fn zgx_model_from_bytes(at_: *mut c_void, len: usize) -> *mut c_void;
        #[cfg(feature = "scene3d")]
        pub fn zgx_model_ready(model: *mut c_void) -> bool;
        #[cfg(feature = "scene3d")]
        pub fn zgx_model_error(model: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        #[cfg(feature = "scene3d")]
        pub fn zgx_model_release(model: *mut c_void);
        #[cfg(feature = "scene3d")]
        pub fn zgx_model_clips(model: *mut c_void) -> i64;
        #[cfg(feature = "scene3d")]
        pub fn zgx_model_clip(model: *mut c_void, index: usize, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> f32;
        #[cfg(feature = "scene3d")]
        pub fn zgx_model_bounds(model: *mut c_void, out: *mut c_void) -> bool;
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_add_model(scene: *mut c_void, model: *mut c_void, parent: u64, transform: *mut c_void, fit: f32) -> u64;
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_model_clip(scene: *mut c_void, group: u64, name: *mut c_void, len: usize, index: i64, seconds: f32);
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_model_cameras(scene: *mut c_void, group: u64, out: *mut c_void, room: usize) -> usize;
        #[cfg(feature = "scene3d")]
        pub fn zgx_scene_model_lights(scene: *mut c_void, group: u64, out: *mut c_void, room: usize) -> usize;
        #[cfg(feature = "video")]
        pub fn zgx_video_render(options: *mut c_void, progress: *mut c_void, error: *mut c_void, data: *mut c_void, user: *mut c_void, out: *mut c_void) -> bool;
        #[cfg(feature = "video")]
        pub fn zgx_video_render_view(c: *mut c_void, options: *mut c_void, build: *mut c_void, progress: *mut c_void, error: *mut c_void, data: *mut c_void, user: *mut c_void, out: *mut c_void) -> bool;
        #[cfg(feature = "video")]
        pub fn zgx_video_render_still(options: *mut c_void, frame: u64, max_width: u32, error: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        #[cfg(feature = "video")]
        pub fn zgx_video_still_pixels(still: *mut c_void, size: *mut c_void, len: *mut c_void) -> *mut c_void;
        #[cfg(feature = "video")]
        pub fn zgx_video_still_write_png(still: *mut c_void, path: H_zgx_str, error: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        #[cfg(feature = "video")]
        pub fn zgx_video_still_release(still: *mut c_void);
        #[cfg(feature = "video")]
        pub fn zgx_video_compositions(script: H_zgx_str, selected: H_zgx_str, props: H_zgx_str, each: *mut c_void, error: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        #[cfg(feature = "video")]
        pub fn zgx_video_stage_new(options: *mut c_void, build: *mut c_void, error: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        #[cfg(feature = "video")]
        pub fn zgx_video_stage_frame(stage: *mut c_void) -> u64;
        #[cfg(feature = "video")]
        pub fn zgx_video_stage_time_of(stage: *mut c_void, frame: u64) -> f64;
        #[cfg(feature = "video")]
        pub fn zgx_video_stage_pixel_size(stage: *mut c_void, out: *mut c_void);
        #[cfg(feature = "video")]
        pub fn zgx_video_stage_step(stage: *mut c_void, to: bool, frame: u64, error: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        #[cfg(feature = "video")]
        pub fn zgx_video_stage_settle(stage: *mut c_void);
        #[cfg(feature = "video")]
        pub fn zgx_video_stage_draw(stage: *mut c_void, out: *mut c_void, len: usize, error: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        #[cfg(feature = "video")]
        pub fn zgx_video_stage_release(stage: *mut c_void);
        #[cfg(feature = "video")]
        pub fn zgx_video_ticks(fps: f64, file_fps: f64, samples: u32, shutter: f64) -> H_zgx_ticks;
        #[cfg(feature = "video")]
        pub fn zgx_video_film_new(c: *mut c_void, options: *mut c_void, build: *mut c_void, error: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        #[cfg(feature = "video")]
        pub fn zgx_video_film_of_script(options: *mut c_void, error: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        #[cfg(feature = "video")]
        pub fn zgx_video_film_frames(film: *mut c_void, out: *mut c_void, at_: *mut c_void) -> u64;
        #[cfg(feature = "video")]
        pub fn zgx_video_film_stage(film: *mut c_void) -> *mut c_void;
        #[cfg(feature = "video")]
        pub fn zgx_video_film_step_to(film: *mut c_void, frame: u64, composition: bool, error: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        #[cfg(feature = "video")]
        pub fn zgx_video_film_skips_frames(film: *mut c_void) -> bool;
        #[cfg(feature = "video")]
        pub fn zgx_video_film_draw(film: *mut c_void, frame: u64, hold_timeout: f64, out: *mut c_void, len: usize, error: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        #[cfg(feature = "video")]
        pub fn zgx_video_film_composition(film: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        #[cfg(feature = "video")]
        pub fn zgx_video_film_tracks(film: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void);
        #[cfg(feature = "video")]
        pub fn zgx_video_film_audio(film: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void);
        #[cfg(feature = "video")]
        pub fn zgx_video_film_release(film: *mut c_void);
        #[cfg(feature = "video")]
        pub fn zgx_video_format_named(name: H_zgx_str) -> u32;
        #[cfg(feature = "video")]
        pub fn zgx_video_format_of_path(path: H_zgx_str) -> u32;
        #[cfg(feature = "video")]
        pub fn zgx_video_format_is(format: u32, which: u32) -> bool;
        #[cfg(feature = "video")]
        pub fn zgx_video_ffmpeg(f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        #[cfg(feature = "video")]
        pub fn zgx_video_concat(parts: *mut c_void, len: usize, output: H_zgx_str, format: u32, audio: H_zgx_str, error: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        #[cfg(feature = "video")]
        pub fn zgx_video_entry_of(path: H_zgx_str, f_: *mut c_void, error: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        #[cfg(feature = "video")]
        pub fn zgx_video_watch_new(script: H_zgx_str, listed: *mut c_void, failed: *mut c_void, error: *mut c_void, data: *mut c_void, user: *mut c_void, free: *mut c_void) -> *mut c_void;
        #[cfg(feature = "video")]
        pub fn zgx_video_watch_compositions(watch: *mut c_void, each: *mut c_void, data: *mut c_void, user: *mut c_void) -> usize;
        #[cfg(feature = "video")]
        pub fn zgx_video_watch_release(watch: *mut c_void);
        #[cfg(feature = "video")]
        pub fn zgx_video_sink_start(options: *mut c_void, error: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        #[cfg(feature = "video")]
        pub fn zgx_video_sink_push(sink: *mut c_void, pixels: *mut c_void, len: usize, error: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        #[cfg(feature = "video")]
        pub fn zgx_video_sink_finish(sink: *mut c_void, error: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        #[cfg(feature = "video")]
        pub fn zgx_video_sound_decode(path: H_zgx_str, error: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        #[cfg(feature = "video")]
        pub fn zgx_video_sound_new(samples: *mut c_void, len: usize) -> *mut c_void;
        #[cfg(feature = "video")]
        pub fn zgx_video_sound_samples(sound: *mut c_void, len: *mut c_void) -> *mut c_void;
        #[cfg(feature = "video")]
        pub fn zgx_video_sound_release(sound: *mut c_void);
        #[cfg(feature = "video")]
        pub fn zgx_video_bars(sound: *mut c_void, seconds: f64, bars: *mut c_void, out: *mut c_void);
        #[cfg(feature = "video")]
        pub fn zgx_video_level(sound: *mut c_void, seconds: f64, floor_db: f32) -> f32;
        #[cfg(feature = "video")]
        pub fn zgx_video_waveform(sound: *mut c_void, seconds: f64, span: f64, out: *mut c_void, count: usize);
        #[cfg(feature = "video")]
        pub fn zgx_video_mix(clips: *mut c_void, count: usize, fps: f64, frames: u64) -> *mut c_void;
        #[cfg(feature = "video")]
        pub fn zgx_video_write_wav(path: H_zgx_str, samples: *mut c_void, len: usize, error: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        #[cfg(feature = "video")]
        pub fn zgx_video_captions(text: H_zgx_str, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> usize;
        #[cfg(feature = "video")]
        pub fn zgx_video_ease(ease: u32, x: f64) -> f64;
        #[cfg(feature = "video")]
        pub fn zgx_video_interpolate(x: f64, input: *mut c_void, output: *mut c_void, count: usize, ease: u32, own: *mut c_void, data: *mut c_void, clamp: bool) -> f64;
        #[cfg(feature = "video")]
        pub fn zgx_video_spring(frame: f64, fps: f64, spring: *mut c_void) -> f64;
        #[cfg(feature = "video")]
        pub fn zgx_video_player_new(runtime: *mut c_void, path: H_zgx_str, scale: f32, error: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        #[cfg(feature = "video")]
        pub fn zgx_video_player_name(p: *mut c_void, len: *mut c_void) -> *mut c_void;
        #[cfg(feature = "video")]
        pub fn zgx_video_player_listen(p: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void);
        #[cfg(feature = "video")]
        pub fn zgx_video_player_open(p: *mut c_void, id: H_zgx_str, props: H_zgx_str, frame: u64, error: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        #[cfg(feature = "video")]
        pub fn zgx_video_player_seek(p: *mut c_void, frame: u64);
        #[cfg(feature = "video")]
        pub fn zgx_video_player_set(p: *mut c_void, which: u32, on: bool);
        #[cfg(feature = "video")]
        pub fn zgx_video_player_reload(p: *mut c_void);
        #[cfg(feature = "video")]
        pub fn zgx_video_player_frame(p: *mut c_void, playing: *mut c_void) -> u64;
        #[cfg(feature = "video")]
        pub fn zgx_video_player_error(p: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        #[cfg(feature = "video")]
        pub fn zgx_video_player_composition(p: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        #[cfg(feature = "video")]
        pub fn zgx_video_player_tracks(p: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void);
        #[cfg(feature = "video")]
        pub fn zgx_video_player_release(p: *mut c_void);
        pub fn zgx_drag_export_item(out: *mut c_void, kind: u32, bytes: H_zgx_str);
        pub fn zgx_area_events();
        pub fn zgx_copy_answer(out: *mut c_void, text: H_zgx_str, html: H_zgx_str, has_html: bool);
        pub fn zgx_copy_answer_type(out: *mut c_void, mime: H_zgx_str, text: H_zgx_str);
        pub fn zgx_bitmap_alpha(w: u32, h_: u32, alpha: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        pub fn zgx_bitmap_rgba(w: u32, h_: u32, pixels: *mut c_void, len: usize) -> *mut c_void;
        pub fn zgx_decode_image(bytes: *mut c_void, len: usize, why: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        pub fn zgx_bitmap_size(bitmap: *mut c_void, out: *mut c_void);
        pub fn zgx_bitmap_pixels(bitmap: *mut c_void, out: *mut c_void, len: usize) -> bool;
        pub fn zgx_bitmap_release(bitmap: *mut c_void);
        pub fn zgx_image_size(path: *mut c_void, len: usize, out: *mut c_void, why: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_shader_new(source: *mut c_void, len: usize, fps: f32, layer: bool, why: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        pub fn zgx_shader_release(shader: *mut c_void);
        pub fn zgx_layer_shader_with(source: *mut c_void, len: usize, fps: f32, passes: *mut c_void, passes_len: usize, images: *mut c_void, images_len: usize, views: *mut c_void, views_len: usize, geometry: *mut c_void, geometry_len: usize, why: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        pub fn zgx_path_new() -> *mut c_void;
        pub fn zgx_path_release(path: *mut c_void);
        pub fn zgx_path_move(path: *mut c_void, x: f32, y: f32);
        pub fn zgx_path_line(path: *mut c_void, x: f32, y: f32);
        pub fn zgx_path_quad(path: *mut c_void, cx: f32, cy: f32, x: f32, y: f32);
        pub fn zgx_path_cubic(path: *mut c_void, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32);
        pub fn zgx_path_arc(path: *mut c_void, cx: f32, cy: f32, r_: f32, start: f32, sweep: f32);
        pub fn zgx_path_rect(path: *mut c_void, x: f32, y: f32, w: f32, h_: f32, r_: f32);
        pub fn zgx_path_ellipse(path: *mut c_void, x: f32, y: f32, w: f32, h_: f32);
        pub fn zgx_path_close(path: *mut c_void);
        pub fn zgx_path_append(path: *mut c_void, other: *mut c_void);
        pub fn zgx_path_transform(path: *mut c_void, m: *mut c_void);
        pub fn zgx_brush_linear(x1: f32, y1: f32, x2: f32, y2: f32, colors: *mut c_void, n_: usize) -> *mut c_void;
        pub fn zgx_brush_radial(cx: f32, cy: f32, r_: f32, ry: f32, colors: *mut c_void, n_: usize, transform: *mut c_void) -> *mut c_void;
        pub fn zgx_brush_conic(cx: f32, cy: f32, angle: f32, colors: *mut c_void, n_: usize, transform: *mut c_void) -> *mut c_void;
        pub fn zgx_brush_at(brush: *mut c_void, offsets: *mut c_void, n_: usize) -> bool;
        pub fn zgx_brush_release(brush: *mut c_void);
        pub fn zgx_canvas_rect(drawing: *mut c_void, x: f32, y: f32, w: f32, h_: f32, paint: *mut c_void, radius: f32);
        pub fn zgx_canvas_circle(drawing: *mut c_void, cx: f32, cy: f32, r_: f32, paint: *mut c_void);
        pub fn zgx_canvas_line(drawing: *mut c_void, x1: f32, y1: f32, x2: f32, y2: f32, paint: *mut c_void, stroke: *mut c_void);
        pub fn zgx_canvas_fill(drawing: *mut c_void, path: *mut c_void, paint: *mut c_void, even_odd: bool);
        pub fn zgx_canvas_stroke(drawing: *mut c_void, path: *mut c_void, paint: *mut c_void, stroke: *mut c_void);
        pub fn zgx_canvas_image(drawing: *mut c_void, bitmap: *mut c_void, path: *mut c_void, len: usize, x: f32, y: f32, w: f32, h_: f32, fit: u32, radius: f32, opacity: f32);
        pub fn zgx_canvas_shadow(drawing: *mut c_void, path: *mut c_void, x: f32, y: f32, blur: f32, spread: f32, paint: *mut c_void);
        pub fn zgx_canvas_clip(drawing: *mut c_void, path: *mut c_void);
        pub fn zgx_canvas_restore(drawing: *mut c_void);
        pub fn zgx_canvas_text(drawing: *mut c_void, text: *mut c_void, len: usize, x: f32, y: f32, style: *mut c_void);
        pub fn zgx_canvas_measure_text(text: *mut c_void, len: usize, style: *mut c_void, out: *mut c_void);
        pub fn zgx_render_canvas(runtime: *mut c_void, render: *mut c_void, draw: *mut c_void, done: *mut c_void, why: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_render_canvas_bitmap(runtime: *mut c_void, render: *mut c_void, draw: *mut c_void, why: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        pub fn zgx_fx_new(name: *mut c_void, name_len: usize, preset: *mut c_void, preset_len: usize, fields: *mut c_void, len: usize, why: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        pub fn zgx_fx_fire(fx: *mut c_void, x: f32, y: f32);
        pub fn zgx_fx_info(fx: *mut c_void, out: *mut c_void);
        pub fn zgx_fx_source(fx: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void);
        pub fn zgx_fx_name(at_: usize, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_fx_release(fx: *mut c_void);
        pub fn zgx_gpu_view_new(paint: *mut c_void, retire: *mut c_void, free: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        pub fn zgx_gpu_view_release(view: *mut c_void);
        pub fn zgx_gpu_view_invalidate(view: *mut c_void);
        pub fn zgx_gpu_view_animate(view: *mut c_void, animating: bool);
        pub fn zgx_gpu_view_set_opaque(view: *mut c_void, opaque: bool);
        pub fn zgx_gpu_view_backend(view: *mut c_void) -> u32;
        pub fn zgx_gpu_view_of(view: *mut c_void) -> *mut c_void;
        pub fn zgx_toast(runtime: *mut c_void, toast: *mut c_void) -> u64;
        pub fn zgx_dismiss_toast(runtime: *mut c_void, id: u64);
        pub fn zgx_clear_toasts(runtime: *mut c_void);
        pub fn zgx_toasts_showing(runtime: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> usize;
        pub fn zgx_set_tooltip_timing(timing: *mut c_void);
        pub fn zgx_area_overlays();
        pub fn zgx_ids_on();
        pub fn zgx_clipboard_read(f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_clipboard_write(at_: *mut c_void, len: usize) -> bool;
        pub fn zgx_clipboard_read_html(f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_clipboard_read_type(mime: *mut c_void, len: usize, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_clipboard_write_content(content: *mut c_void, done: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_clipboard_write_html(text: H_zgx_str, html: H_zgx_str) -> bool;
        pub fn zgx_clipboard_read_image(f_: *mut c_void, data: *mut c_void, user: *mut c_void);
        pub fn zgx_clipboard_write_image(bitmap: *mut c_void, done: *mut c_void, data: *mut c_void, user: *mut c_void);
        pub fn zgx_open_url(at_: *mut c_void, len: usize) -> bool;
        pub fn zgx_badge(at_: *mut c_void, len: usize) -> bool;
        pub fn zgx_notify(title: *mut c_void, title_len: usize, body: *mut c_void, body_len: usize, tag: *mut c_void, tag_len: usize, done: *mut c_void, data: *mut c_void, user: *mut c_void);
        pub fn zgx_notification_clicked(tag: *mut c_void, tag_len: usize, f_: *mut c_void, data: *mut c_void, user: *mut c_void);
        pub fn zgx_open_files(picker: *mut c_void, done: *mut c_void, data: *mut c_void, user: *mut c_void);
        pub fn zgx_save_file(picker: *mut c_void, done: *mut c_void, data: *mut c_void, user: *mut c_void);
        pub fn zgx_open_folder(picker: *mut c_void, done: *mut c_void, data: *mut c_void, user: *mut c_void);
        #[cfg(feature = "fetch")]
        pub fn zgx_fetch(runtime: *mut c_void, request: *mut c_void, calls: *mut c_void) -> u64;
        #[cfg(feature = "fetch")]
        pub fn zgx_fetch_cancel(id: u64);
        pub fn zgx_prefers(runtime: *mut c_void) -> u32;
        pub fn zgx_modifiers(runtime: *mut c_void) -> u32;
        pub fn zgx_on_open(f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> u64;
        pub fn zgx_on_open_release(id: u64) -> bool;
        pub fn zgx_open_urls(urls: *mut c_void, count: usize);
        pub fn zgx_folder_grant(path: H_zgx_str, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_folder_resolve(grant: *mut c_void, len: usize, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_folder_release(path: H_zgx_str);
        #[cfg(feature = "socket")]
        pub fn zgx_socket_open(runtime: *mut c_void, options: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void, free: *mut c_void) -> *mut c_void;
        #[cfg(feature = "socket")]
        pub fn zgx_socket_state(socket: *mut c_void, which: u32) -> *mut c_void;
        #[cfg(feature = "socket")]
        pub fn zgx_socket_send(socket: *mut c_void, at_: *mut c_void, len: usize, binary: bool) -> bool;
        #[cfg(feature = "socket")]
        pub fn zgx_socket_close(socket: *mut c_void);
        #[cfg(feature = "socket")]
        pub fn zgx_socket_reconnect(socket: *mut c_void);
        #[cfg(feature = "socket")]
        pub fn zgx_socket_error(socket: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        #[cfg(feature = "socket")]
        pub fn zgx_socket_release(socket: *mut c_void);
        pub fn zgx_headless_save_into(headless: *mut c_void, dir: H_zgx_str);
        pub fn zgx_headless_click_notification(headless: *mut c_void, tag: H_zgx_str);
        pub fn zgx_headless_download(f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        #[cfg(feature = "socket")]
        pub fn zgx_headless_sockets(headless: *mut c_void, echo: bool);
        pub fn zgx_theme_default(runtime: *mut c_void, name: *mut c_void, len: usize) -> bool;
        pub fn zgx_theme_register(runtime: *mut c_void, json: *mut c_void, len: usize, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_theme_names(runtime: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void);
        pub fn zgx_theme_current(runtime: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> u32;
        pub fn zgx_theme_follow_system(runtime: *mut c_void, dark: *mut c_void, dark_len: usize, light: *mut c_void, light_len: usize);
        pub fn zgx_theme_get(runtime: *mut c_void, token: u32, color: *mut c_void, number: *mut c_void, text: *mut c_void, shadows: *mut c_void, data: *mut c_void, user: *mut c_void) -> u32;
        pub fn zgx_effect_new(runtime: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        pub fn zgx_effect_release(effect: *mut c_void);
        pub fn zgx_batch(runtime: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void);
        pub fn zgx_timer_new(ms: f64, repeat: bool, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        pub fn zgx_timer_running(timer: *mut c_void) -> bool;
        pub fn zgx_timer_stop(timer: *mut c_void);
        pub fn zgx_now() -> f64;
        pub fn zgx_ref_new(runtime: *mut c_void) -> *mut c_void;
        pub fn zgx_ref_release(ref_: *mut c_void);
        pub fn zgx_ref_count(ref_: *mut c_void) -> u32;
        pub fn zgx_ref_selector(ref_: *mut c_void, out: *mut c_void, cap: usize) -> usize;
        pub fn zgx_ref_bounds(ref_: *mut c_void, out: *mut c_void) -> bool;
        pub fn zgx_ref_hold_out(ref_: *mut c_void) -> bool;
        pub fn zgx_ref_focus(ref_: *mut c_void, scroll: bool) -> bool;
        pub fn zgx_ref_blur(ref_: *mut c_void);
        pub fn zgx_ref_select_all(ref_: *mut c_void) -> bool;
        pub fn zgx_ref_scroll_into_view(ref_: *mut c_void, block: u32, inline_: u32, animate: i32) -> bool;
        pub fn zgx_ref_scroll_to_row(ref_: *mut c_void, index: u64, align: u32) -> bool;
        pub fn zgx_ref_lock_pointer(ref_: *mut c_void) -> bool;
        pub fn zgx_ref_unlock_pointer(ref_: *mut c_void);
        pub fn zgx_list_new(runtime: *mut c_void, items: *mut c_void, count: usize) -> *mut c_void;
        pub fn zgx_list_release(list: *mut c_void);
        pub fn zgx_list_len(list: *mut c_void) -> u64;
        pub fn zgx_list_at(list: *mut c_void, index: u64, out: *mut c_void) -> bool;
        pub fn zgx_list_read(list: *mut c_void, out: *mut c_void, room: u64) -> u64;
        pub fn zgx_list_index_of(list: *mut c_void, word: u64) -> i64;
        pub fn zgx_list_push(list: *mut c_void, word: u64);
        pub fn zgx_list_insert(list: *mut c_void, index: u64, word: u64);
        pub fn zgx_list_remove(list: *mut c_void, index: u64, out: *mut c_void) -> bool;
        pub fn zgx_list_set(list: *mut c_void, index: u64, word: u64) -> bool;
        pub fn zgx_list_move(list: *mut c_void, from: u64, to: u64);
        pub fn zgx_list_replace(list: *mut c_void, items: *mut c_void, count: usize);
        pub fn zgx_ref_selection(r_: *mut c_void, bytes: bool, out: *mut c_void) -> bool;
        pub fn zgx_ref_set_selection(r_: *mut c_void, anchor: u64, focus: u64, bytes: bool) -> bool;
        pub fn zgx_ref_replace_selection(r_: *mut c_void, text: *mut c_void, len: usize) -> bool;
        pub fn zgx_ref_edit(r_: *mut c_void, edit: u32, extend: bool) -> bool;
        pub fn zgx_ref_history_limits(r_: *mut c_void, entries: u64, bytes: u64) -> bool;
        pub fn zgx_ref_select_all_text(r_: *mut c_void) -> bool;
        pub fn zgx_ref_copy(r_: *mut c_void, cut: bool, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_ref_range_boxes(r_: *mut c_void, start: u64, end: u64, bytes: bool, out: *mut c_void, cap: usize) -> usize;
        pub fn zgx_ref_scroll_info(r_: *mut c_void, out: *mut c_void) -> bool;
        pub fn zgx_ref_text_metrics(r_: *mut c_void, width: f32, out: *mut c_void) -> bool;
        pub fn zgx_ref_snapshot(r_: *mut c_void, max_width: u32) -> *mut c_void;
        pub fn zgx_state_int_peek(state: *mut c_void) -> i64;
        pub fn zgx_state_num_peek(state: *mut c_void) -> f64;
        pub fn zgx_state_bool_peek(state: *mut c_void) -> bool;
        pub fn zgx_state_str_peek(state: *mut c_void, out: *mut c_void, cap: usize) -> usize;
        pub fn zgx_state_str_sub(state: *mut c_void, from: usize, to: usize, out: *mut c_void, cap: usize) -> usize;
        pub fn zgx_state_str_find(state: *mut c_void, query: *mut c_void, len: usize, match_case: bool, limit: usize, out: *mut c_void, cap: usize, more: *mut c_void) -> usize;
        pub fn zgx_frames_begin(window_ms: f64, done: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        pub fn zgx_frames_finish(measure: *mut c_void);
        pub fn zgx_frames_free(measure: *mut c_void);
        pub fn zgx_use_context(name: *mut c_void, len: usize, out: *mut c_void) -> bool;
        pub fn zgx_persist_storage(app_id: *mut c_void, app_id_len: usize, dir: *mut c_void, dir_len: usize) -> bool;
        pub fn zgx_persist_int(runtime: *mut c_void, key_: *mut c_void, len: usize, initial: i64) -> *mut c_void;
        pub fn zgx_persist_num(runtime: *mut c_void, key_: *mut c_void, len: usize, initial: f64) -> *mut c_void;
        pub fn zgx_persist_bool(runtime: *mut c_void, key_: *mut c_void, len: usize, initial: bool) -> *mut c_void;
        pub fn zgx_persist_str(runtime: *mut c_void, key_: *mut c_void, len: usize, initial: *mut c_void, initial_len: usize) -> *mut c_void;
        pub fn zgx_persist_save();
        pub fn zgx_ref_holds(r_: *mut c_void, other: *mut c_void) -> bool;
        pub fn zgx_ref_editing(r_: *mut c_void) -> bool;
        pub fn zgx_ref_assistive(r_: *mut c_void) -> bool;
        pub fn zgx_ref_refresh_ms(r_: *mut c_void) -> f64;
        pub fn zgx_ref_pointer(r_: *mut c_void, out: *mut c_void) -> bool;
        pub fn zgx_ref_layout_bounds(r_: *mut c_void, out: *mut c_void) -> bool;
        pub fn zgx_ref_text_geometry(r_: *mut c_void) -> u64;
        pub fn zgx_ref_after_layout(r_: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_ref_on_layout(r_: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_untracked(runtime: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void);
        pub fn zgx_settle(runtime: *mut c_void);
        pub fn zgx_load_font(bytes: *mut c_void, len: usize, family: *mut c_void, why: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_replace_font(bytes: *mut c_void, len: usize, family: *mut c_void, why: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_fade_now() -> f64;
        pub fn zgx_number(n_: f64, decimals: i32, flags: u32, sign: u32, currency: *mut c_void, currency_len: usize, f_: *mut c_void, data: *mut c_void, user: *mut c_void);
        pub fn zgx_shortcut_text(keys: *mut c_void, len: usize, f_: *mut c_void, data: *mut c_void, user: *mut c_void);
        pub fn zgx_i18n_load(runtime: *mut c_void, dir: *mut c_void, dir_len: usize, source: *mut c_void, source_len: usize, why: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_t(runtime: *mut c_void, key_: *mut c_void, key_len: usize, args_: *mut c_void, len: usize) -> *mut c_void;
        pub fn zgx_message_key(state: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_locale_set(locale: *mut c_void, len: usize);
        pub fn zgx_locale_get(tracked: bool, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_locale_current(f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_locale_direction() -> u32;
        pub fn zgx_locales(f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_markdown_view_on();
        pub fn zgx_markdown(text: *mut c_void, len: usize, flags: u32, f_: *mut c_void, data: *mut c_void, user: *mut c_void);
        pub fn zgx_markdown_parser_new(flags: u32) -> *mut c_void;
        pub fn zgx_markdown_parser_set(parser: *mut c_void, text: *mut c_void, len: usize, f_: *mut c_void, data: *mut c_void, user: *mut c_void);
        pub fn zgx_markdown_parser_set_lazy(parser: *mut c_void, text: *mut c_void, len: usize, threshold: usize, f_: *mut c_void, data: *mut c_void, user: *mut c_void);
        pub fn zgx_markdown_parser_step(parser: *mut c_void, budget: usize, first: i64, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_markdown_parser_free(parser: *mut c_void);
        pub fn zgx_headless_copy(headless: *mut c_void, text: *mut c_void, len: usize, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_window_main() -> u64;
        pub fn zgx_window_open_now(window: u64) -> bool;
        pub fn zgx_window_bool(window: u64, which: u32) -> *mut c_void;
        pub fn zgx_window_num(window: u64, which: u32) -> *mut c_void;
        pub fn zgx_window_rect(window: u64, which: u32, out: *mut c_void) -> bool;
        pub fn zgx_window_transition(window: u64, duration: *mut c_void) -> u32;
        pub fn zgx_window_popups(window: u64, out: *mut c_void, cap: usize) -> usize;
        pub fn zgx_window_info_get(window: u64, out: *mut c_void) -> bool;
        pub fn zgx_window_last_error(window: u64, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_window_displays(window: u64, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_window_hold_frames(window: u64, ms: f64);
        pub fn zgx_window_find(window: u64, op: u32, query: *mut c_void, len: usize) -> bool;
        pub fn zgx_window_find_status(window: u64, out: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_window_selected_text(window: u64, html: bool, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_window_selection(window: u64, look_up: bool) -> bool;
        pub fn zgx_window_set_flag(window: u64, which: u32, on: bool);
        pub fn zgx_window_set_size(window: u64, which: u32, width: f64, height: f64);
        pub fn zgx_window_set_bounds(window: u64, x: i32, y: i32, width: u32, height: u32, placed: bool);
        pub fn zgx_window_set_title(window: u64, at_: *mut c_void, len: usize);
        pub fn zgx_window_set_glass(window: u64, glass: u32, plain: bool);
        pub fn zgx_window_set_appearance(window: u64, appearance: u32);
        pub fn zgx_window_set_frame_rate(window: u64, hz: f64);
        pub fn zgx_window_do(window: u64, what: u32);
        pub fn zgx_window_open(options: *mut c_void, build: *mut c_void, data: *mut c_void, user: *mut c_void, free: *mut c_void) -> u64;
        pub fn zgx_window_declare(open: *mut c_void, options: *mut c_void, build: *mut c_void, data: *mut c_void, user: *mut c_void, free: *mut c_void) -> u64;
        pub fn zgx_window_forget(declared: u64);
        pub fn zgx_windows_follow(items: *mut c_void) -> u64;
        pub fn zgx_on_menu_action(f_: *mut c_void, data: *mut c_void, user: *mut c_void);
        pub fn zgx_set_menus(menus: *mut c_void, len: usize, error: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_set_menu_state(action: *mut c_void, len: usize, enabled: u32, checked: u32) -> bool;
        pub fn zgx_has_native_app_menu() -> bool;
        pub fn zgx_window_context_menu(window: u64, menu: *mut c_void, x: f64, y: f64) -> bool;
        pub fn zgx_window_on_close_request(f_: *mut c_void, data: *mut c_void, user: *mut c_void, free: *mut c_void) -> bool;
        pub fn zgx_window_on_closed(f_: *mut c_void, data: *mut c_void, user: *mut c_void, free: *mut c_void) -> bool;
        pub fn zgx_command_add(command: *mut c_void, run: *mut c_void, data: *mut c_void, user: *mut c_void, free: *mut c_void) -> bool;
        pub fn zgx_command_remove(id: *mut c_void, len: usize) -> bool;
        pub fn zgx_command_run(id: *mut c_void, len: usize) -> bool;
        pub fn zgx_shortcut_owner(keys: *mut c_void, len: usize, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> bool;
        pub fn zgx_prompt(window: u64, title: H_zgx_str, description: H_zgx_str, level: u32, buttons: u32, done: *mut c_void, data: *mut c_void, user: *mut c_void);
        pub fn zgx_app_run_with(options: *mut c_void, setup: *mut c_void, data: *mut c_void) -> i32;
        pub fn zgx_app_quit();
        pub fn zgx_release_thread_heap();
        pub fn zgx_issue_report(runtime: *mut c_void, kind: u32, at_: *mut c_void, len: usize);
        pub fn zgx_issue_listen(runtime: *mut c_void, f_: *mut c_void, data: *mut c_void, user: *mut c_void) -> *mut c_void;
        pub fn zgx_issue_listener_release(listener: *mut c_void);
    }
}

pub(super) unsafe fn h_rs_RawAtom(e: &mut Edge, v: &H_rs_RawAtom, at: u32) {
    unsafe {
        h_zgx_str(e, &v.key_, at + 0);
        e.wr(at + 16, v.from);
        e.wr(at + 24, v.to);
        h_zgx_str(e, &v.data, at + 32);
        h_zgx_str(e, &v.bg, at + 48);
        h_zgx_str(e, &v.name, at + 64);
        { let g = e.out_with(v.style, v.style_len as usize, 32, 8, |e, v: &H_zgx_prop, at| h_zgx_prop(e, v, at)); e.wr(at + 80, g); }
        e.wr(at + 88, v.style_len as u64);
    }
}

pub(super) unsafe fn g_rs_RawAtom(e: &mut Edge, at: u32) -> H_rs_RawAtom {
    let mut v: H_rs_RawAtom = unsafe { std::mem::zeroed() };
    unsafe {
        v.key_ = g_zgx_str(e, at + 0);
        v.from = e.rd(at + 16);
        v.to = e.rd(at + 24);
        v.data = g_zgx_str(e, at + 32);
        v.bg = g_zgx_str(e, at + 48);
        v.name = g_zgx_str(e, at + 64);
        v.style_len = e.rd::<u64>(at + 88) as usize;
        v.style = e.array(e.rd::<u32>(at + 80), v.style_len as usize, 32, |e, at| g_zgx_prop(e, at));
    }
    v
}

pub(super) unsafe fn g_rs_RawBackgroundLayer(e: &mut Edge, at: u32) -> H_rs_RawBackgroundLayer {
    let mut v: H_rs_RawBackgroundLayer = unsafe { std::mem::zeroed() };
    unsafe {
        v.angle = e.rd(at + 0);
        v.stop_count = e.rd::<u64>(at + 8) as usize;
        v.bg_image = g_zgx_str(e, at + 16);
        v.bg_size = g_zgx_str(e, at + 32);
        v.bg_position = g_zgx_str(e, at + 48);
        v.bg_repeat = g_zgx_str(e, at + 64);
        v.bg_clip = g_zgx_str(e, at + 80);
        v.bg_origin = g_zgx_str(e, at + 96);
        v.bg_attachment = g_zgx_str(e, at + 112);
        v.stops = e.ptr(e.rd::<u32>(at + 4));
    }
    v
}

pub(super) unsafe fn g_rs_RawLineMark(e: &mut Edge, at: u32) -> H_rs_RawLineMark {
    let mut v: H_rs_RawLineMark = unsafe { std::mem::zeroed() };
    unsafe {
        v.x = e.rd(at + 0);
        v.y = e.rd(at + 4);
        v.w = e.rd(at + 8);
        v.h_ = e.rd(at + 12);
        v.bottom = e.rd(at + 16);
        v.radius = e.rd(at + 20);
        v.border_width = e.rd(at + 24);
        v.label_size = e.rd(at + 28);
        v.fill = e.rd(at + 32);
        v.border_color = e.rd(at + 36);
        v.label_color = e.rd(at + 40);
        v.fill_tag = e.rd(at + 44);
        v.border_tag = e.rd(at + 45);
        v.label_tag = e.rd(at + 46);
        v.flags = e.rd(at + 47);
        v.label = g_zgx_str(e, at + 48);
    }
    v
}

pub(super) unsafe fn h_rs_RawLostAtom(e: &mut Edge, v: &H_rs_RawLostAtom, at: u32) {
    unsafe {
        h_rs_RawAtom(e, &v.atom, at + 0);
        h_zgx_str(e, &v.label, at + 96);
    }
}

pub(super) unsafe fn h_rs_RawSelectionCopy(e: &mut Edge, v: &H_rs_RawSelectionCopy, at: u32) {
    unsafe {
        h_zgx_str(e, &v.text, at + 0);
        h_zgx_str(e, &v.html, at + 16);
        { let g = e.out_with(v.leaves, v.leaves_len as usize, 16, 8, |e, v: &H_zgx_str, at| h_zgx_str(e, v, at)); e.wr(at + 32, g); }
        e.wr(at + 40, v.leaves_len as u64);
        { let g = e.out_with(v.rows, v.rows_len as usize, 32, 8, |e, v: &H_rs_RawSelectedRows, at| h_rs_RawSelectedRows(e, v, at)); e.wr(at + 48, g); }
        e.wr(at + 56, v.rows_len as u64);
    }
}

pub(super) unsafe fn h_rs_RawSelectedRows(e: &mut Edge, v: &H_rs_RawSelectedRows, at: u32) {
    unsafe {
        h_zgx_str(e, &v.list, at + 0);
        e.wr(at + 16, v.first);
        e.wr(at + 24, v.last);
    }
}

pub(super) unsafe fn g_zgx_anime_state(e: &mut Edge, at: u32) -> H_zgx_anime_state {
    let mut v: H_zgx_anime_state = unsafe { std::mem::zeroed() };
    unsafe {
        v.name = g_zgx_str(e, at + 0);
        v.state = e.handle(e.rd::<u32>(at + 16));
    }
    v
}

pub(super) unsafe fn g_zgx_app_command(e: &mut Edge, at: u32) -> H_zgx_app_command {
    let mut v: H_zgx_app_command = unsafe { std::mem::zeroed() };
    unsafe {
        v.id = g_zgx_str(e, at + 0);
        v.title = g_zgx_str(e, at + 16);
        v.menu = g_zgx_str(e, at + 32);
        v.key_ = g_zgx_str(e, at + 48);
        v.flags = e.rd(at + 64);
        v.key_state = e.handle(e.rd::<u32>(at + 68));
    }
    v
}

pub(super) unsafe fn g_zgx_app_options(e: &mut Edge, at: u32) -> H_zgx_app_options {
    let mut v: H_zgx_app_options = unsafe { std::mem::zeroed() };
    unsafe {
        v.window = g_zgx_window_options(e, at + 0);
        v.application_id = g_zgx_str(e, at + 184);
        v.desktop_id = g_zgx_str(e, at + 200);
        v.keep_running = e.rd(at + 216);
        let calls = Calls::shared(e.plugin(), [e.rd::<u32>(at + 220), 0, 0, 0, 0, 0, 0, 0], e.rd::<u32>(at + 224), e.rd::<u32>(at + 228));
        v.on_event = if e.rd::<u32>(at + 220) == 0 { ptr::null_mut() } else { t_zgx_app_event_fn::<0> as *mut c_void };
        v.data = calls;
    }
    v
}

pub(super) unsafe fn h_zgx_atom(e: &mut Edge, v: &H_zgx_atom, at: u32) {
    unsafe {
        h_zgx_str(e, &v.key_, at + 0);
        e.wr(at + 16, v.from);
        e.wr(at + 24, v.to);
        h_zgx_str(e, &v.data, at + 32);
        h_zgx_str(e, &v.bg, at + 48);
        h_zgx_str(e, &v.name, at + 64);
    }
}

pub(super) unsafe fn g_zgx_atom(e: &mut Edge, at: u32) -> H_zgx_atom {
    let mut v: H_zgx_atom = unsafe { std::mem::zeroed() };
    unsafe {
        v.key_ = g_zgx_str(e, at + 0);
        v.from = e.rd(at + 16);
        v.to = e.rd(at + 24);
        v.data = g_zgx_str(e, at + 32);
        v.bg = g_zgx_str(e, at + 48);
        v.name = g_zgx_str(e, at + 64);
    }
    v
}

pub(super) unsafe fn h_zgx_audio_clip(e: &mut Edge, v: &H_zgx_audio_clip, at: u32) {
    unsafe {
        h_zgx_str(e, &v.src, at + 0);
        e.wr(at + 16, v.from);
        e.wr(at + 24, v.timed);
        e.wr(at + 32, v.duration);
        e.wr(at + 40, v.trim);
        e.wr(at + 48, v.volume);
        e.wr(at + 56, v.fade_in);
        e.wr(at + 64, v.fade_out);
        e.wr(at + 72, v.looped);
        e.wr(at + 73, v.optional);
        { let g = e.out(v.volumes, (v.volumes_len as usize) * 4, 4); e.wr(at + 76, g); }
        e.wr(at + 80, v.volumes_len as u64);
    }
}

pub(super) unsafe fn g_zgx_audio_clip(e: &mut Edge, at: u32) -> H_zgx_audio_clip {
    let mut v: H_zgx_audio_clip = unsafe { std::mem::zeroed() };
    unsafe {
        v.src = g_zgx_str(e, at + 0);
        v.from = e.rd(at + 16);
        v.timed = e.rd(at + 24);
        v.duration = e.rd(at + 32);
        v.trim = e.rd(at + 40);
        v.volume = e.rd(at + 48);
        v.fade_in = e.rd(at + 56);
        v.fade_out = e.rd(at + 64);
        v.looped = e.rd(at + 72);
        v.optional = e.rd(at + 73);
        v.volumes_len = e.rd::<u64>(at + 80) as usize;
        v.volumes = e.ptr(e.rd::<u32>(at + 76));
    }
    v
}

pub(super) unsafe fn g_zgx_bars(e: &mut Edge, at: u32) -> H_zgx_bars {
    let mut v: H_zgx_bars = unsafe { std::mem::zeroed() };
    unsafe {
        v.count = e.rd::<u64>(at + 0) as usize;
        v.low = e.rd(at + 8);
        v.high = e.rd(at + 12);
        v.floor_db = e.rd(at + 16);
    }
    v
}

pub(super) unsafe fn g_zgx_clipboard(e: &mut Edge, at: u32) -> H_zgx_clipboard {
    let mut v: H_zgx_clipboard = unsafe { std::mem::zeroed() };
    unsafe {
        v.text = g_zgx_str(e, at + 0);
        v.html = g_zgx_str(e, at + 16);
        v.has_html = e.rd(at + 32);
        v.type_count = e.rd::<u64>(at + 40) as usize;
        v.image_len = e.rd::<u64>(at + 56) as usize;
        v.types = e.array(e.rd::<u32>(at + 36), 2 * v.type_count as usize, 16, |e, at| g_zgx_str(e, at));
        v.image = e.ptr(e.rd::<u32>(at + 48));
    }
    v
}

pub(super) unsafe fn h_zgx_composition_info(e: &mut Edge, v: &H_zgx_composition_info, at: u32) {
    unsafe {
        h_zgx_str(e, &v.id, at + 0);
        e.wr(at + 16, v.width);
        e.wr(at + 20, v.height);
        e.wr(at + 24, v.fps);
        e.wr(at + 32, v.duration);
        h_zgx_str(e, &v.props, at + 40);
        h_zgx_str(e, &v.defaults, at + 56);
        h_zgx_str(e, &v.schema, at + 72);
    }
}

pub(super) unsafe fn g_zgx_custom_effect(e: &mut Edge, at: u32) -> H_zgx_custom_effect {
    let mut v: H_zgx_custom_effect = unsafe { std::mem::zeroed() };
    unsafe {
        v.count = e.rd::<u64>(at + 8) as usize;
        v.parameters = e.array(e.rd::<u32>(at + 0), v.count as usize, 32, |e, at| g_zgx_effect_parameter(e, at));
        v.side = e.handle(e.rd::<u32>(at + 40));
        let calls = Calls::make(e.plugin(), [e.rd::<u32>(at + 16), e.rd::<u32>(at + 20), e.rd::<u32>(at + 24), 0, 0, 0, 0, 0], e.rd::<u32>(at + 28), e.rd::<u32>(at + 32), e.rd::<u32>(at + 36));
        v.prepare = if e.rd::<u32>(at + 16) == 0 { ptr::null_mut() } else { t_zgx_effect_prepare_fn::<0> as *mut c_void };
        v.process = if e.rd::<u32>(at + 20) == 0 { ptr::null_mut() } else { t_zgx_effect_process_fn::<1> as *mut c_void };
        v.tail = if e.rd::<u32>(at + 24) == 0 { ptr::null_mut() } else { t_zgx_effect_tail_fn::<2> as *mut c_void };
        v.free = free_calls as *mut c_void;
        v.data = calls;
    }
    v
}

pub(super) unsafe fn h_zgx_display(e: &mut Edge, v: &H_zgx_display, at: u32) {
    unsafe {
        e.wr(at + 0, v.index);
        h_zgx_str(e, &v.name, at + 8);
        e.wr(at + 24, v.x);
        e.wr(at + 28, v.y);
        e.wr(at + 32, v.width);
        e.wr(at + 36, v.height);
        e.wr(at + 40, v.scale);
        e.wr(at + 48, v.refresh_hz);
        e.wr(at + 56, v.primary);
    }
}

pub(super) unsafe fn g_zgx_effect(e: &mut Edge, at: u32) -> H_zgx_effect {
    let mut v: H_zgx_effect = unsafe { std::mem::zeroed() };
    unsafe {
        v.kind = e.rd(at + 0);
        v.values = e.rd(at + 4);
        for i in 0..8 { let at = at + 36 + i * 4; v.states[i as usize] = e.handle(e.rd::<u32>(at)); }
        v.slope = e.rd(at + 68);
        v.longest = e.rd(at + 72);
    }
    v
}

pub(super) unsafe fn g_zgx_effect_parameter(e: &mut Edge, at: u32) -> H_zgx_effect_parameter {
    let mut v: H_zgx_effect_parameter = unsafe { std::mem::zeroed() };
    unsafe {
        v.name = g_zgx_str(e, at + 0);
        v.default_value = e.rd(at + 16);
        v.min = e.rd(at + 20);
        v.max = e.rd(at + 24);
        v.wraps = e.rd(at + 28);
    }
    v
}

pub(super) unsafe fn g_zgx_emitter(e: &mut Edge, at: u32) -> H_zgx_emitter {
    let mut v: H_zgx_emitter = unsafe { std::mem::zeroed() };
    unsafe {
        v.falloff = g_zgx_falloff(e, at + 0);
        v.coned = e.rd(at + 28);
        v.cone = e.rd(at + 32);
        v.facing = e.rd(at + 44);
        v.gain = e.rd(at + 56);
        v.doppler = e.rd(at + 60);
    }
    v
}

pub(super) unsafe fn g_zgx_encode_options(e: &mut Edge, at: u32) -> H_zgx_encode_options {
    let mut v: H_zgx_encode_options = unsafe { std::mem::zeroed() };
    unsafe {
        v.format = e.rd(at + 0);
        v.output = g_zgx_str(e, at + 8);
        v.width = e.rd(at + 24);
        v.height = e.rd(at + 28);
        v.fps = e.rd(at + 32);
        v.quality = e.rd(at + 40);
        v.audio = g_zgx_str(e, at + 48);
        v.first_index = e.rd::<u64>(at + 64) as usize;
    }
    v
}

pub(super) unsafe fn h_zgx_event(e: &mut Edge, v: &H_zgx_event, at: u32) {
    unsafe {
        e.wr(at + 0, v.kind);
        e.wr(at + 4, v.flags);
        e.wr(at + 8, v.clicks);
        e.wr(at + 12, v.button);
        e.wr(at + 16, v.x);
        e.wr(at + 20, v.y);
        e.wr(at + 24, v.local_x);
        e.wr(at + 28, v.local_y);
        e.wr(at + 32, v.dx);
        e.wr(at + 36, v.dy);
        e.wr(at + 40, v.scale);
        e.wr(at + 44, v.width);
        e.wr(at + 48, v.height);
        { let g = e.out(v.key_, (v.key_len as usize) * 1, 1); e.wr(at + 52, g); }
        e.wr(at + 56, v.key_len as u64);
        { let g = e.out(v.code, (v.code_len as usize) * 1, 1); e.wr(at + 64, g); }
        e.wr(at + 72, v.code_len as u64);
    }
}

pub(super) unsafe fn g_zgx_falloff(e: &mut Edge, at: u32) -> H_zgx_falloff {
    let mut v: H_zgx_falloff = unsafe { std::mem::zeroed() };
    unsafe {
        v.kind = e.rd(at + 0);
        v.reference = e.rd(at + 4);
        v.max = e.rd(at + 8);
        v.rolloff = e.rd(at + 12);
        let calls = Calls::shared(e.plugin(), [e.rd::<u32>(at + 16), 0, 0, 0, 0, 0, 0, 0], e.rd::<u32>(at + 20), e.rd::<u32>(at + 24));
        v.curve = if e.rd::<u32>(at + 16) == 0 { ptr::null_mut() } else { t_zgx_falloff_fn::<0> as *mut c_void };
        v.data = calls;
    }
    v
}

pub(super) unsafe fn g_zgx_fetch_calls(e: &mut Edge, at: u32) -> H_zgx_fetch_calls {
    let mut v: H_zgx_fetch_calls = unsafe { std::mem::zeroed() };
    unsafe {
        let calls = Calls::shared(e.plugin(), [e.rd::<u32>(at + 0), e.rd::<u32>(at + 4), e.rd::<u32>(at + 8), e.rd::<u32>(at + 12), 0, 0, 0, 0], e.rd::<u32>(at + 16), e.rd::<u32>(at + 20));
        v.done = if e.rd::<u32>(at + 0) == 0 { ptr::null_mut() } else { t_zgx_fetched_fn::<0> as *mut c_void };
        v.chunk = if e.rd::<u32>(at + 4) == 0 { ptr::null_mut() } else { t_zgx_chunk_fn::<1> as *mut c_void };
        v.event = if e.rd::<u32>(at + 8) == 0 { ptr::null_mut() } else { t_zgx_server_event_fn::<2> as *mut c_void };
        v.progress = if e.rd::<u32>(at + 12) == 0 { ptr::null_mut() } else { t_zgx_progress_fn::<3> as *mut c_void };
        v.data = calls;
    }
    v
}

pub(super) unsafe fn g_zgx_foreground(e: &mut Edge, at: u32) -> H_zgx_foreground {
    let mut v: H_zgx_foreground = unsafe { std::mem::zeroed() };
    unsafe {
        v.name = g_zgx_str(e, at + 0);
        v.pid = e.rd(at + 16);
        v.idle = e.rd(at + 20);
        v.has_status = e.rd(at + 21);
        v.status = g_zgx_program_status(e, at + 24);
    }
    v
}

pub(super) unsafe fn g_zgx_form_field(e: &mut Edge, at: u32) -> H_zgx_form_field {
    let mut v: H_zgx_form_field = unsafe { std::mem::zeroed() };
    unsafe {
        v.value_tag = e.rd(at + 0);
        v.value = e.handle(e.rd::<u32>(at + 4));
        v.touched = e.handle(e.rd::<u32>(at + 8));
        v.error = e.handle(e.rd::<u32>(at + 12));
        v.ref_ = e.handle(e.rd::<u32>(at + 16));
        let calls = Calls::shared(e.plugin(), [e.rd::<u32>(at + 20), 0, 0, 0, 0, 0, 0, 0], e.rd::<u32>(at + 24), e.rd::<u32>(at + 28));
        v.submit = if e.rd::<u32>(at + 20) == 0 { ptr::null_mut() } else { t_zgx_free::<0> as *mut c_void };
        v.data = calls;
    }
    v
}

pub(super) unsafe fn h_zgx_frames(e: &mut Edge, v: &H_zgx_frames, at: u32) {
    unsafe {
        e.wr(at + 0, v.start_ms);
        { let g = e.out(v.times, (v.count as usize) * 8, 8); e.wr(at + 8, g); }
        e.wr(at + 16, v.count as u64);
        e.wr(at + 24, v.long_frames as u64);
        e.wr(at + 32, v.duration_ms);
        e.wr(at + 40, v.settled_ms);
        e.wr(at + 48, v.blocked_ms);
        e.wr(at + 56, v.capped);
    }
}

pub(super) unsafe fn g_zgx_fx_field(e: &mut Edge, at: u32) -> H_zgx_fx_field {
    let mut v: H_zgx_fx_field = unsafe { std::mem::zeroed() };
    unsafe {
        v.name_len = e.rd::<u64>(at + 8) as usize;
        v.kind = e.rd(at + 16);
        v.number = e.rd(at + 20);
        v.rgba = e.rd(at + 24);
        v.text_len = e.rd::<u64>(at + 32) as usize;
        v.name = e.ptr(e.rd::<u32>(at + 0));
        v.text = e.ptr(e.rd::<u32>(at + 28));
    }
    v
}

pub(super) unsafe fn h_zgx_gpu_frame(e: &mut Edge, v: &H_zgx_gpu_frame, at: u32) {
    unsafe {
        e.wr(at + 0, v.backend);
        e.wr(at + 4, v.queue_family);
        { let g = e.hold(v.device); e.wr(at + 8, g); }
        { let g = e.hold(v.queue); e.wr(at + 12, g); }
        { let g = e.hold(v.texture); e.wr(at + 16, g); }
        { let g = e.hold(v.instance); e.wr(at + 20, g); }
        { let g = e.hold(v.physical_device); e.wr(at + 24, g); }
        { let g = e.hold(v.get_instance_proc_addr); e.wr(at + 28, g); }
        e.wr(at + 32, v.format);
        e.wr(at + 36, v.srgb_format);
        e.wr(at + 40, v.width);
        e.wr(at + 44, v.height);
        e.wr(at + 48, v.scale);
        e.wr(at + 56, v.time);
    }
}

pub(super) unsafe fn h_zgx_grid_column(e: &mut Edge, v: &H_zgx_grid_column, at: u32) {
    unsafe {
        h_zgx_str(e, &v.id, at + 0);
        h_zgx_str(e, &v.title, at + 16);
        e.wr(at + 32, v.width);
        e.wr(at + 36, v.min_width);
        e.wr(at + 40, v.flags);
    }
}

pub(super) unsafe fn g_zgx_grid_column(e: &mut Edge, at: u32) -> H_zgx_grid_column {
    let mut v: H_zgx_grid_column = unsafe { std::mem::zeroed() };
    unsafe {
        v.id = g_zgx_str(e, at + 0);
        v.title = g_zgx_str(e, at + 16);
        v.width = e.rd(at + 32);
        v.min_width = e.rd(at + 36);
        v.flags = e.rd(at + 40);
    }
    v
}

pub(super) unsafe fn g_zgx_item_windows(e: &mut Edge, at: u32) -> H_zgx_item_windows {
    let mut v: H_zgx_item_windows = unsafe { std::mem::zeroed() };
    unsafe {
        v.count = e.handle(e.rd::<u32>(at + 0));
        let calls = Calls::make(e.plugin(), [e.rd::<u32>(at + 4), e.rd::<u32>(at + 8), e.rd::<u32>(at + 12), e.rd::<u32>(at + 16), 0, 0, 0, 0], e.rd::<u32>(at + 20), e.rd::<u32>(at + 24), e.rd::<u32>(at + 28));
        v.keys = if e.rd::<u32>(at + 4) == 0 { ptr::null_mut() } else { t_zgx_keys::<0> as *mut c_void };
        v.options = if e.rd::<u32>(at + 8) == 0 { ptr::null_mut() } else { t_zgx_item_options::<1> as *mut c_void };
        v.build = if e.rd::<u32>(at + 12) == 0 { ptr::null_mut() } else { t_zgx_item_build::<2> as *mut c_void };
        v.closed = if e.rd::<u32>(at + 16) == 0 { ptr::null_mut() } else { t_zgx_item_closed::<3> as *mut c_void };
        v.free = free_calls as *mut c_void;
        v.data = calls;
    }
    v
}

pub(super) unsafe fn g_zgx_key_binding(e: &mut Edge, at: u32) -> H_zgx_key_binding {
    let mut v: H_zgx_key_binding = unsafe { std::mem::zeroed() };
    unsafe {
        v.keys = g_zgx_str(e, at + 0);
        v.when = g_zgx_str(e, at + 16);
        v.code = g_zgx_str(e, at + 32);
        v.action = e.rd(at + 48);
        v.reserved = e.rd(at + 56);
    }
    v
}

pub(super) unsafe fn g_zgx_menu(e: &mut Edge, at: u32) -> H_zgx_menu {
    let mut v: H_zgx_menu = unsafe { std::mem::zeroed() };
    unsafe {
        v.label = g_zgx_str(e, at + 0);
        v.entries_len = e.rd::<u64>(at + 24) as usize;
        v.entries = e.array(e.rd::<u32>(at + 16), v.entries_len as usize, 96, |e, at| g_zgx_menu_entry(e, at));
    }
    v
}

pub(super) unsafe fn g_zgx_menu_entry(e: &mut Edge, at: u32) -> H_zgx_menu_entry {
    let mut v: H_zgx_menu_entry = unsafe { std::mem::zeroed() };
    unsafe {
        v.kind = e.rd(at + 0);
        v.flags = e.rd(at + 4);
        v.standard = e.rd(at + 8);
        v.label = g_zgx_str(e, at + 16);
        v.action = g_zgx_str(e, at + 32);
        v.keys = g_zgx_str(e, at + 48);
        v.submenu = g_zgx_menu(e, at + 64);
    }
    v
}

pub(super) unsafe fn g_zgx_paint(e: &mut Edge, at: u32) -> H_zgx_paint {
    let mut v: H_zgx_paint = unsafe { std::mem::zeroed() };
    unsafe {
        v.tag = e.rd(at + 0);
        v.word = e.rd(at + 4);
        v.brush = e.handle(e.rd::<u32>(at + 8));
    }
    v
}

pub(super) unsafe fn g_zgx_palette_command(e: &mut Edge, at: u32) -> H_zgx_palette_command {
    let mut v: H_zgx_palette_command = unsafe { std::mem::zeroed() };
    unsafe {
        v.id = g_zgx_str(e, at + 0);
        v.title = g_zgx_str(e, at + 16);
        v.detail = g_zgx_str(e, at + 32);
        v.keys = g_zgx_str(e, at + 48);
    }
    v
}

pub(super) unsafe fn g_zgx_picker(e: &mut Edge, at: u32) -> H_zgx_picker {
    let mut v: H_zgx_picker = unsafe { std::mem::zeroed() };
    unsafe {
        v.title = g_zgx_str(e, at + 0);
        v.directory = g_zgx_str(e, at + 16);
        v.file_name = g_zgx_str(e, at + 32);
        v.filters_len = e.rd::<u64>(at + 56) as usize;
        v.multiple = e.rd(at + 64);
        v.filters = e.array(e.rd::<u32>(at + 48), v.filters_len as usize, 32, |e, at| g_zgx_filter(e, at));
    }
    v
}

pub(super) unsafe fn g_zgx_filter(e: &mut Edge, at: u32) -> H_zgx_filter {
    let mut v: H_zgx_filter = unsafe { std::mem::zeroed() };
    unsafe {
        v.name = g_zgx_str(e, at + 0);
        v.extensions = g_zgx_str(e, at + 16);
    }
    v
}

pub(super) unsafe fn g_zgx_play(e: &mut Edge, at: u32) -> H_zgx_play {
    let mut v: H_zgx_play = unsafe { std::mem::zeroed() };
    unsafe {
        v.gain = e.rd(at + 4);
        v.pan = e.rd(at + 8);
        v.pitch = e.rd(at + 12);
        v.at_ = e.rd(at + 32);
        v.loop_start = e.rd(at + 40);
        v.loop_end = e.rd(at + 48);
        v.fade_in = e.rd(at + 56);
        v.fade_curve = e.rd(at + 64);
        v.law = e.rd(at + 68);
        v.priority = e.rd(at + 72);
        v.looping = e.rd(at + 73);
        v.cutoff = e.rd(at + 76);
        v.offset = e.rd(at + 80);
        for i in 0..2 { let at = at + 88 + i * 4; v.send_buses[i as usize] = e.handle(e.rd::<u32>(at)); }
        v.send_levels = e.rd(at + 96);
        v.bus = e.handle(e.rd::<u32>(at + 0));
        v.gain_state = e.handle(e.rd::<u32>(at + 16));
        v.pan_state = e.handle(e.rd::<u32>(at + 20));
        v.pitch_state = e.handle(e.rd::<u32>(at + 24));
    }
    v
}

pub(super) unsafe fn h_zgx_player_event(e: &mut Edge, v: &H_zgx_player_event, at: u32) {
    unsafe {
        e.wr(at + 0, v.kind);
        e.wr(at + 8, v.frame);
        e.wr(at + 16, v.width);
        e.wr(at + 20, v.height);
        { let g = e.out(v.pixels, (v.pixels_len as usize) * 1, 1); e.wr(at + 24, g); }
        e.wr(at + 32, v.pixels_len as u64);
        h_zgx_str(e, &v.text, at + 40);
    }
}

pub(super) unsafe fn h_zgx_program_status(e: &mut Edge, v: &H_zgx_program_status, at: u32) {
    unsafe {
        e.wr(at + 0, v.state);
        e.wr(at + 4, v.progress);
        e.wr(at + 8, v.child_blocked);
        e.wr(at + 16, v.since_ms);
        h_zgx_str(e, &v.kind, at + 24);
        h_zgx_str(e, &v.app, at + 40);
        h_zgx_str(e, &v.title, at + 56);
        h_zgx_str(e, &v.msg, at + 72);
    }
}

pub(super) unsafe fn g_zgx_program_status(e: &mut Edge, at: u32) -> H_zgx_program_status {
    let mut v: H_zgx_program_status = unsafe { std::mem::zeroed() };
    unsafe {
        v.state = e.rd(at + 0);
        v.progress = e.rd(at + 4);
        v.child_blocked = e.rd(at + 8);
        v.since_ms = e.rd(at + 16);
        v.kind = g_zgx_str(e, at + 24);
        v.app = g_zgx_str(e, at + 40);
        v.title = g_zgx_str(e, at + 56);
        v.msg = g_zgx_str(e, at + 72);
    }
    v
}

pub(super) unsafe fn g_zgx_raw_anim(e: &mut Edge, at: u32) -> H_zgx_raw_anim {
    let mut v: H_zgx_raw_anim = unsafe { std::mem::zeroed() };
    unsafe {
        v.curve = e.rd(at + 0);
        v.ms = e.rd(at + 4);
        v.stiffness = e.rd(at + 8);
        v.damping = e.rd(at + 12);
        v.yoyo = e.rd(at + 16);
        v.fps = e.rd(at + 24);
        v.ease_len = e.rd::<u64>(at + 40) as usize;
        v.from = g_zgx_prop(e, at + 48);
        v.to = g_zgx_prop(e, at + 80);
        v.ease = e.ptr(e.rd::<u32>(at + 32));
    }
    v
}

pub(super) unsafe fn g_zgx_recipe(e: &mut Edge, at: u32) -> H_zgx_recipe {
    let mut v: H_zgx_recipe = unsafe { std::mem::zeroed() };
    unsafe {
        v.layers_len = e.rd::<u64>(at + 8) as usize;
        v.props_len = e.rd::<u64>(at + 24) as usize;
        v.options = e.rd(at + 32);
        v.layers = e.ptr(e.rd::<u32>(at + 0));
        v.props = e.array(e.rd::<u32>(at + 16), v.props_len as usize, 32, |e, at| g_zgx_prop(e, at));
    }
    v
}

pub(super) unsafe fn g_zgx_render(e: &mut Edge, at: u32) -> H_zgx_render {
    let mut v: H_zgx_render = unsafe { std::mem::zeroed() };
    unsafe {
        v.width = e.rd(at + 0);
        v.height = e.rd(at + 4);
        v.scale = e.rd(at + 8);
        v.x = e.rd(at + 12);
        v.y = e.rd(at + 16);
        v.format = e.rd(at + 20);
        v.quality = e.rd(at + 24);
        v.background = g_zgx_paint(e, at + 28);
    }
    v
}

pub(super) unsafe fn g_zgx_render_options(e: &mut Edge, at: u32) -> H_zgx_render_options {
    let mut v: H_zgx_render_options = unsafe { std::mem::zeroed() };
    unsafe {
        v.output = g_zgx_str(e, at + 0);
        v.script = g_zgx_str(e, at + 16);
        v.composition = g_zgx_str(e, at + 32);
        v.props = g_zgx_str(e, at + 48);
        v.format = e.rd(at + 64);
        v.scale = e.rd(at + 68);
        v.fps = e.rd(at + 72);
        v.ranged = e.rd(at + 80);
        v.first = e.rd(at + 88);
        v.last = e.rd(at + 96);
        v.transparent = e.rd(at + 104);
        v.quality = e.rd(at + 108);
        v.samples = e.rd(at + 112);
        v.shutter = e.rd(at + 120);
        v.mute = e.rd(at + 128);
        v.hold_timeout = e.rd(at + 136);
        v.concurrency = e.rd(at + 144);
        v.every_nth = e.rd(at + 152);
    }
    v
}

pub(super) unsafe fn g_zgx_request(e: &mut Edge, at: u32) -> H_zgx_request {
    let mut v: H_zgx_request = unsafe { std::mem::zeroed() };
    unsafe {
        v.url = g_zgx_str(e, at + 0);
        v.method = g_zgx_str(e, at + 16);
        v.header_count = e.rd::<u64>(at + 40) as usize;
        v.body = g_zgx_str(e, at + 48);
        v.has_body = e.rd(at + 64);
        v.file = g_zgx_str(e, at + 72);
        v.part_count = e.rd::<u64>(at + 96) as usize;
        v.headers = e.array(e.rd::<u32>(at + 32), 2 * v.header_count as usize, 16, |e, at| g_zgx_str(e, at));
        v.parts = e.array(e.rd::<u32>(at + 88), v.part_count as usize, 40, |e, at| g_zgx_form_part(e, at));
    }
    v
}

pub(super) unsafe fn g_zgx_form_part(e: &mut Edge, at: u32) -> H_zgx_form_part {
    let mut v: H_zgx_form_part = unsafe { std::mem::zeroed() };
    unsafe {
        v.name = g_zgx_str(e, at + 0);
        v.value = g_zgx_str(e, at + 16);
        v.is_file = e.rd(at + 32);
    }
    v
}

pub(super) unsafe fn h_zgx_response(e: &mut Edge, v: &H_zgx_response, at: u32) {
    unsafe {
        e.wr(at + 0, v.status);
        { let g = e.out_with(v.headers, 2 * v.header_count as usize, 16, 8, |e, v: &H_zgx_str, at| h_zgx_str(e, v, at)); e.wr(at + 4, g); }
        e.wr(at + 8, v.header_count as u64);
        h_zgx_str(e, &v.body, at + 16);
        h_zgx_str(e, &v.error, at + 32);
    }
}

pub(super) unsafe fn h_zgx_scheme_request(e: &mut Edge, v: &H_zgx_scheme_request, at: u32) {
    unsafe {
        e.wr(at + 0, v.web_view);
        h_zgx_str(e, &v.url, at + 8);
        h_zgx_str(e, &v.main_document_url, at + 24);
        h_zgx_str(e, &v.method, at + 40);
        h_zgx_str(e, &v.headers, at + 56);
        { let g = e.out(v.body, (v.body_len as usize) * 1, 1); e.wr(at + 72, g); }
        e.wr(at + 80, v.body_len as u64);
    }
}

pub(super) unsafe fn g_zgx_scrollbar_style(e: &mut Edge, at: u32) -> H_zgx_scrollbar_style {
    let mut v: H_zgx_scrollbar_style = unsafe { std::mem::zeroed() };
    unsafe {
        v.platform = e.rd(at + 0);
        v.thickness = e.rd(at + 4);
        v.active_thickness = e.rd(at + 8);
        v.strip = e.rd(at + 12);
        v.side = e.rd(at + 16);
        v.ends = e.rd(at + 20);
        v.inset = e.rd(at + 24);
        v.min_thumb = e.rd(at + 28);
        v.linger = e.rd(at + 32);
        v.fade = e.rd(at + 40);
        v.fade_in = e.rd(at + 48);
        v.ease = e.rd(at + 49);
        v.active_color = e.rd(at + 60);
        v.track_fill = e.rd(at + 61);
        v.press_jumps = e.rd(at + 62);
        v.linger_from_scroll = e.rd(at + 63);
        v.focusable = e.rd(at + 64);
        v.always_overlay = e.rd(at + 65);
        v.accessible = e.rd(at + 66);
        v.track = e.handle(e.rd::<u32>(at + 52));
        v.hint = e.handle(e.rd::<u32>(at + 56));
    }
    v
}

pub(super) unsafe fn h_zgx_semantics(e: &mut Edge, v: &H_zgx_semantics, at: u32) {
    unsafe {
        h_zgx_str(e, &v.role, at + 0);
        h_zgx_str(e, &v.name, at + 16);
        h_zgx_str(e, &v.value, at + 32);
        h_zgx_str(e, &v.description, at + 48);
        h_zgx_str(e, &v.error, at + 64);
        e.wr(at + 80, v.states);
        e.wr(at + 84, v.level);
        e.wr(at + 88, v.live);
        e.wr(at + 96, v.numeric);
    }
}

pub(super) unsafe fn h_zgx_server_event(e: &mut Edge, v: &H_zgx_server_event, at: u32) {
    unsafe {
        h_zgx_str(e, &v.event, at + 0);
        h_zgx_str(e, &v.data, at + 16);
        h_zgx_str(e, &v.id, at + 32);
        e.wr(at + 48, v.has_id);
    }
}

pub(super) unsafe fn h_zgx_session_event(e: &mut Edge, v: &H_zgx_session_event, at: u32) {
    unsafe {
        e.wr(at + 0, v.kind);
        h_zgx_str(e, &v.text, at + 8);
        h_zgx_str(e, &v.body, at + 24);
        e.wr(at + 40, v.code);
        e.wr(at + 48, v.has_code);
        e.wr(at + 52, v.progress);
        e.wr(at + 56, v.value);
        e.wr(at + 64, v.duration_ms);
        { let g = e.hold(v.request); e.wr(at + 72, g); }
    }
}

pub(super) unsafe fn g_zgx_session_options(e: &mut Edge, at: u32) -> H_zgx_session_options {
    let mut v: H_zgx_session_options = unsafe { std::mem::zeroed() };
    unsafe {
        v.command = g_zgx_str(e, at + 0);
        v.cwd = g_zgx_str(e, at + 16);
        v.env_len = e.rd::<u64>(at + 40) as usize;
        v.scrollback = e.rd::<u64>(at + 48) as usize;
        v.env = e.array(e.rd::<u32>(at + 32), 2 * v.env_len as usize, 16, |e, at| g_zgx_str(e, at));
    }
    v
}

pub(super) unsafe fn g_zgx_shader_image(e: &mut Edge, at: u32) -> H_zgx_shader_image {
    let mut v: H_zgx_shader_image = unsafe { std::mem::zeroed() };
    unsafe {
        v.name_len = e.rd::<u64>(at + 8) as usize;
        v.name = e.ptr(e.rd::<u32>(at + 0));
        v.bitmap = e.handle(e.rd::<u32>(at + 16));
    }
    v
}

pub(super) unsafe fn g_zgx_shader_pass(e: &mut Edge, at: u32) -> H_zgx_shader_pass {
    let mut v: H_zgx_shader_pass = unsafe { std::mem::zeroed() };
    unsafe {
        v.name_len = e.rd::<u64>(at + 8) as usize;
        v.source_len = e.rd::<u64>(at + 24) as usize;
        v.width = e.rd(at + 32);
        v.height = e.rd(at + 36);
        v.scale = e.rd(at + 40);
        v.format = e.rd(at + 44);
        v.steps = e.rd(at + 48);
        v.feedback = e.rd(at + 52);
        v.once = e.rd(at + 53);
        v.name = e.ptr(e.rd::<u32>(at + 0));
        v.source = e.ptr(e.rd::<u32>(at + 16));
    }
    v
}

pub(super) unsafe fn g_zgx_shader_view(e: &mut Edge, at: u32) -> H_zgx_shader_view {
    let mut v: H_zgx_shader_view = unsafe { std::mem::zeroed() };
    unsafe {
        v.name_len = e.rd::<u64>(at + 8) as usize;
        v.name = e.ptr(e.rd::<u32>(at + 0));
        v.view = e.handle(e.rd::<u32>(at + 16));
    }
    v
}

pub(super) unsafe fn g_zgx_socket_options(e: &mut Edge, at: u32) -> H_zgx_socket_options {
    let mut v: H_zgx_socket_options = unsafe { std::mem::zeroed() };
    unsafe {
        v.url = g_zgx_str(e, at + 0);
        v.protocol_count = e.rd::<u64>(at + 24) as usize;
        v.reconnect = e.rd(at + 32);
        v.min = e.rd(at + 40);
        v.max = e.rd(at + 48);
        v.factor = e.rd(at + 56);
        v.jitter = e.rd(at + 64);
        v.attempts = e.rd(at + 72);
        v.max_buffered = e.rd(at + 80);
        v.protocols = e.array(e.rd::<u32>(at + 16), v.protocol_count as usize, 16, |e, at| g_zgx_str(e, at));
    }
    v
}

pub(super) unsafe fn g_zgx_stage_options(e: &mut Edge, at: u32) -> H_zgx_stage_options {
    let mut v: H_zgx_stage_options = unsafe { std::mem::zeroed() };
    unsafe {
        v.width = e.rd(at + 0);
        v.height = e.rd(at + 4);
        v.fps = e.rd(at + 8);
        v.scale = e.rd(at + 16);
        v.background = e.rd(at + 20);
        v.font_count = e.rd::<u64>(at + 32) as usize;
        v.fonts = e.array(e.rd::<u32>(at + 24), v.font_count as usize, 16, |e, at| g_zgx_str(e, at));
    }
    v
}

pub(super) unsafe fn h_zgx_str(e: &mut Edge, v: &H_zgx_str, at: u32) {
    unsafe {
        { let g = e.out(v.at_, (v.len as usize) * 1, 1); e.wr(at + 0, g); }
        e.wr(at + 8, v.len as u64);
    }
}

pub(super) unsafe fn g_zgx_str(e: &mut Edge, at: u32) -> H_zgx_str {
    let mut v: H_zgx_str = unsafe { std::mem::zeroed() };
    unsafe {
        v.len = e.rd::<u64>(at + 8) as usize;
        v.at_ = e.ptr(e.rd::<u32>(at + 0));
    }
    v
}

pub(super) unsafe fn g_zgx_stroke(e: &mut Edge, at: u32) -> H_zgx_stroke {
    let mut v: H_zgx_stroke = unsafe { std::mem::zeroed() };
    unsafe {
        v.width = e.rd(at + 0);
        v.cap = e.rd(at + 4);
        v.join = e.rd(at + 8);
        v.draw = e.rd(at + 12);
        v.dash_len = e.rd::<u64>(at + 24) as usize;
        v.dash_offset = e.rd(at + 32);
        v.draw_from = e.rd(at + 36);
        v.draw_to = e.rd(at + 40);
        v.dash = e.ptr(e.rd::<u32>(at + 16));
    }
    v
}

pub(super) unsafe fn h_zgx_term_event(e: &mut Edge, v: &H_zgx_term_event, at: u32) {
    unsafe {
        e.wr(at + 0, v.kind);
        h_zgx_str(e, &v.text, at + 8);
        h_zgx_str(e, &v.body, at + 24);
        e.wr(at + 40, v.code);
        e.wr(at + 48, v.has_code);
        e.wr(at + 49, v.alive);
        e.wr(at + 56, v.duration_ms);
    }
}

pub(super) unsafe fn g_zgx_term_event(e: &mut Edge, at: u32) -> H_zgx_term_event {
    let mut v: H_zgx_term_event = unsafe { std::mem::zeroed() };
    unsafe {
        v.kind = e.rd(at + 0);
        v.text = g_zgx_str(e, at + 8);
        v.body = g_zgx_str(e, at + 24);
        v.code = e.rd(at + 40);
        v.has_code = e.rd(at + 48);
        v.alive = e.rd(at + 49);
        v.duration_ms = e.rd(at + 56);
    }
    v
}

pub(super) unsafe fn g_zgx_term_options(e: &mut Edge, at: u32) -> H_zgx_term_options {
    let mut v: H_zgx_term_options = unsafe { std::mem::zeroed() };
    unsafe {
        v.command = g_zgx_str(e, at + 0);
        v.cwd = g_zgx_str(e, at + 16);
        v.env_len = e.rd::<u64>(at + 40) as usize;
        v.font_size = e.rd(at + 48);
        v.env = e.array(e.rd::<u32>(at + 32), 2 * v.env_len as usize, 16, |e, at| g_zgx_str(e, at));
    }
    v
}

pub(super) unsafe fn g_zgx_text_style(e: &mut Edge, at: u32) -> H_zgx_text_style {
    let mut v: H_zgx_text_style = unsafe { std::mem::zeroed() };
    unsafe {
        v.size = e.rd(at + 0);
        v.weight = e.rd(at + 4);
        v.line_height = e.rd(at + 8);
        v.letter_spacing = e.rd(at + 12);
        v.width = e.rd(at + 16);
        v.align = e.rd(at + 20);
        v.baseline = e.rd(at + 24);
        v.flags = e.rd(at + 28);
        v.font_len = e.rd::<u64>(at + 40) as usize;
        v.color = g_zgx_paint(e, at + 48);
        v.font = e.ptr(e.rd::<u32>(at + 32));
        v.transform = e.ptr(e.rd::<u32>(at + 60));
    }
    v
}

pub(super) unsafe fn g_zgx_theme_token(e: &mut Edge, at: u32) -> H_zgx_theme_token {
    let mut v: H_zgx_theme_token = unsafe { std::mem::zeroed() };
    unsafe {
        v.token = e.rd(at + 0);
        v.len = e.rd::<u64>(at + 8) as usize;
        v.expr = e.ptr(e.rd::<u32>(at + 4));
    }
    v
}

pub(super) unsafe fn g_zgx_toast_spec(e: &mut Edge, at: u32) -> H_zgx_toast_spec {
    let mut v: H_zgx_toast_spec = unsafe { std::mem::zeroed() };
    unsafe {
        v.title = g_zgx_str(e, at + 0);
        v.body = g_zgx_str(e, at + 16);
        v.kind = e.rd(at + 32);
        v.duration_ms = e.rd(at + 40);
        v.action_label = g_zgx_str(e, at + 48);
        let calls = Calls::shared(e.plugin(), [e.rd::<u32>(at + 64), 0, 0, 0, 0, 0, 0, 0], e.rd::<u32>(at + 68), e.rd::<u32>(at + 72));
        v.action = if e.rd::<u32>(at + 64) == 0 { ptr::null_mut() } else { t_zgx_callback::<0> as *mut c_void };
        v.data = calls;
    }
    v
}

pub(super) unsafe fn g_zgx_tree(e: &mut Edge, at: u32) -> H_zgx_tree {
    let mut v: H_zgx_tree = unsafe { std::mem::zeroed() };
    unsafe {
        v.nodes_len = e.rd::<u64>(at + 8) as usize;
        v.props_len = e.rd::<u64>(at + 24) as usize;
        v.kids_len = e.rd::<u64>(at + 40) as usize;
        v.nodes = e.ptr(e.rd::<u32>(at + 0));
        v.props = e.array(e.rd::<u32>(at + 16), v.props_len as usize, 32, |e, at| g_zgx_prop(e, at));
        v.kids = e.ptr(e.rd::<u32>(at + 32));
    }
    v
}

pub(super) unsafe fn g_zgx_tree_item(e: &mut Edge, at: u32) -> H_zgx_tree_item {
    let mut v: H_zgx_tree_item = unsafe { std::mem::zeroed() };
    unsafe {
        v.id = g_zgx_str(e, at + 0);
        v.label = g_zgx_str(e, at + 16);
        v.parent = e.rd(at + 32);
    }
    v
}

pub(super) unsafe fn g_zgx_triangles(e: &mut Edge, at: u32) -> H_zgx_triangles {
    let mut v: H_zgx_triangles = unsafe { std::mem::zeroed() };
    unsafe {
        v.positions_len = e.rd::<u64>(at + 8) as usize;
        v.indices_len = e.rd::<u64>(at + 24) as usize;
        v.normals_len = e.rd::<u64>(at + 40) as usize;
        v.colors_len = e.rd::<u64>(at + 56) as usize;
        v.face_normals_len = e.rd::<u64>(at + 72) as usize;
        v.face_colors_len = e.rd::<u64>(at + 88) as usize;
        v.uvs_len = e.rd::<u64>(at + 104) as usize;
        v.flat = e.rd(at + 112);
        v.second_uvs_len = e.rd::<u64>(at + 120) as usize;
        v.joints_len = e.rd::<u64>(at + 136) as usize;
        v.weights_len = e.rd::<u64>(at + 152) as usize;
        v.morph_targets = e.rd::<u64>(at + 160) as usize;
        v.morph_positions_len = e.rd::<u64>(at + 176) as usize;
        v.morph_normals_len = e.rd::<u64>(at + 192) as usize;
        v.positions = e.ptr(e.rd::<u32>(at + 0));
        v.indices = e.ptr(e.rd::<u32>(at + 16));
        v.normals = e.ptr(e.rd::<u32>(at + 32));
        v.colors = e.ptr(e.rd::<u32>(at + 48));
        v.face_normals = e.ptr(e.rd::<u32>(at + 64));
        v.face_colors = e.ptr(e.rd::<u32>(at + 80));
        v.uvs = e.ptr(e.rd::<u32>(at + 96));
        v.second_uvs = e.ptr(e.rd::<u32>(at + 116));
        v.joints = e.ptr(e.rd::<u32>(at + 128));
        v.weights = e.ptr(e.rd::<u32>(at + 144));
        v.morph_positions = e.ptr(e.rd::<u32>(at + 168));
        v.morph_normals = e.ptr(e.rd::<u32>(at + 184));
    }
    v
}

pub(super) unsafe fn h_zgx_video_clock(e: &mut Edge, v: &H_zgx_video_clock, at: u32) {
    unsafe {
        { let g = e.hold(v.frame); e.wr(at + 0, g); }
        e.wr(at + 8, v.offset);
        e.wr(at + 16, v.duration);
        e.wr(at + 24, v.fps);
    }
}

pub(super) unsafe fn h_zgx_web_event(e: &mut Edge, v: &H_zgx_web_event, at: u32) {
    unsafe {
        e.wr(at + 0, v.kind);
        h_zgx_str(e, &v.url, at + 8);
        h_zgx_str(e, &v.text, at + 24);
        h_zgx_str(e, &v.origin, at + 40);
        e.wr(at + 56, v.main_frame);
    }
}

pub(super) unsafe fn g_zgx_web_event(e: &mut Edge, at: u32) -> H_zgx_web_event {
    let mut v: H_zgx_web_event = unsafe { std::mem::zeroed() };
    unsafe {
        v.kind = e.rd(at + 0);
        v.url = g_zgx_str(e, at + 8);
        v.text = g_zgx_str(e, at + 24);
        v.origin = g_zgx_str(e, at + 40);
        v.main_frame = e.rd(at + 56);
    }
    v
}

pub(super) unsafe fn g_zgx_web_options(e: &mut Edge, at: u32) -> H_zgx_web_options {
    let mut v: H_zgx_web_options = unsafe { std::mem::zeroed() };
    unsafe {
        v.profile = g_zgx_str(e, at + 0);
        v.user_agent = g_zgx_str(e, at + 16);
        v.transparent = e.rd(at + 32);
        v.favicons = e.rd(at + 33);
        v.inspectable = e.rd(at + 34);
        v.messages = e.rd(at + 35);
        v.new_windows = e.rd(at + 36);
        v.accelerated = e.rd(at + 37);
        v.engine = e.rd(at + 40);
        v.script_count = e.rd::<u64>(at + 48) as usize;
        v.scheme_count = e.rd::<u64>(at + 64) as usize;
        v.scripts = e.array(e.rd::<u32>(at + 44), v.script_count as usize, 24, |e, at| g_zgx_user_script(e, at));
        v.schemes = e.array(e.rd::<u32>(at + 56), v.scheme_count as usize, 32, |e, at| g_zgx_scheme(e, at));
    }
    v
}

pub(super) unsafe fn g_zgx_scheme(e: &mut Edge, at: u32) -> H_zgx_scheme {
    let mut v: H_zgx_scheme = unsafe { std::mem::zeroed() };
    unsafe {
        v.scheme = g_zgx_str(e, at + 0);
        let calls = Calls::make(e.plugin(), [e.rd::<u32>(at + 16), 0, 0, 0, 0, 0, 0, 0], e.rd::<u32>(at + 20), e.rd::<u32>(at + 24), e.rd::<u32>(at + 28));
        v.f_ = if e.rd::<u32>(at + 16) == 0 { ptr::null_mut() } else { t_zgx_scheme_fn::<0> as *mut c_void };
        v.free = free_calls as *mut c_void;
        v.data = calls;
    }
    v
}

pub(super) unsafe fn g_zgx_user_script(e: &mut Edge, at: u32) -> H_zgx_user_script {
    let mut v: H_zgx_user_script = unsafe { std::mem::zeroed() };
    unsafe {
        v.source = g_zgx_str(e, at + 0);
        v.main_frame_only = e.rd(at + 16);
    }
    v
}

pub(super) unsafe fn g_zgx_window(e: &mut Edge, at: u32) -> H_zgx_window {
    let mut v: H_zgx_window = unsafe { std::mem::zeroed() };
    unsafe {
        v.title_len = e.rd::<u64>(at + 8) as usize;
        v.width = e.rd(at + 16);
        v.height = e.rd(at + 24);
        v.title = e.ptr(e.rd::<u32>(at + 0));
    }
    v
}

pub(super) unsafe fn g_zgx_window_options(e: &mut Edge, at: u32) -> H_zgx_window_options {
    let mut v: H_zgx_window_options = unsafe { std::mem::zeroed() };
    unsafe {
        v.title = g_zgx_str(e, at + 0);
        v.width = e.rd(at + 16);
        v.height = e.rd(at + 24);
        v.min_width = e.rd(at + 32);
        v.min_height = e.rd(at + 40);
        v.max_width = e.rd(at + 48);
        v.max_height = e.rd(at + 56);
        v.x = e.rd(at + 64);
        v.y = e.rd(at + 68);
        v.under_x = e.rd(at + 72);
        v.under_y = e.rd(at + 80);
        v.max_frame_rate = e.rd(at + 88);
        v.caption_height = e.rd(at + 96);
        v.frame_autosave = g_zgx_str(e, at + 104);
        v.tabbing_id = g_zgx_str(e, at + 120);
        v.display = e.rd(at + 136);
        v.display_name = g_zgx_str(e, at + 144);
        v.flags = e.rd(at + 160);
        v.titlebar = e.rd(at + 164);
        v.glass = e.rd(at + 168);
        v.tabbing = e.rd(at + 172);
        v.visible = e.handle(e.rd::<u32>(at + 176));
    }
    v
}

pub(super) unsafe extern "C" fn t_rs_anim_anime_ClipFn<const K: usize>(animation: *mut c_void, data: *mut c_void, user: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"anim_anime_ClipFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(e.hold(animation) as i32), Val::I32(gd as i32), Val::I32(gu as i32)];
        let r = e.call("zgx_guest_rs_anim_anime_ClipFn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_anim_anime_NumFn<const K: usize>(n_: f64, data: *mut c_void, user: *mut c_void) -> f64 {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"anim_anime_NumFn\0") else { return std::mem::zeroed() };
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::F64(n_.to_bits()), Val::I32(gd as i32), Val::I32(gu as i32)];
        let r = e.call("zgx_guest_rs_anim_anime_NumFn", &args, 1);
        let back = r.map_or(0., |v| v.unwrap_f64());
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_rs_anim_anime_ScopeFn<const K: usize>(scope: *mut c_void, data: *mut c_void, user: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"anim_anime_ScopeFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(e.hold(scope) as i32), Val::I32(gd as i32), Val::I32(gu as i32)];
        let r = e.call("zgx_guest_rs_anim_anime_ScopeFn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_anim_anime_TargetFn<const K: usize>(index: u32, count: u32, out: *mut c_void, data: *mut c_void, user: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"anim_anime_TargetFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let n2 = if out.is_null() { 0 } else { 1 };
        let g2 = e.room(ptr::null(), n2 * 48, 8);
        let args = [Val::I32(f as i32), Val::I32(index as i32), Val::I32(count as i32), Val::I32(g2 as i32), Val::I32(gd as i32), Val::I32(gu as i32)];
        let r = e.call("zgx_guest_rs_anim_anime_TargetFn", &args, 0);
        for k in 0..n2 { *(out as *mut H_zgx_anime_value).add(k) = g_zgx_anime_value(&mut e, g2 + k as u32 * 48); }
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_components_CellFn<const K: usize>(data: *mut c_void, user: *mut c_void, row: u64, column: *mut c_void, column_len: usize) -> H_zgx_str {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"components_CellFn\0") else { return std::mem::zeroed() };
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let ret = e.room(ptr::null(), 16, 8);
        let args = [Val::I32(f as i32), Val::I32(ret as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(row as i64), Val::I32(e.out(column as *const c_void, (column_len as usize) * 1, 1) as i32), Val::I64(column_len as i64)];
        let r = e.call("zgx_guest_rs_components_CellFn", &args, 0);
        let back = g_zgx_str(&mut e, ret);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_rs_components_ColumnsFn<const K: usize>(data: *mut c_void, user: *mut c_void, columns: *mut c_void, len: usize) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"components_ColumnsFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out_with(columns as *const c_void, len as usize, 48, 8, |e, v: &H_zgx_grid_column, at| h_zgx_grid_column(e, v, at)) as i32), Val::I64(len as i64)];
        let r = e.call("zgx_guest_rs_components_ColumnsFn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_components_DayFn<const K: usize>(data: *mut c_void, user: *mut c_void, day: *mut c_void, len: usize, weekday: u32) -> bool {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"components_DayFn\0") else { return std::mem::zeroed() };
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out(day as *const c_void, (len as usize) * 1, 1) as i32), Val::I64(len as i64), Val::I32(weekday as i32)];
        let r = e.call("zgx_guest_rs_components_DayFn", &args, 1);
        let back = r.map_or(false, |v| v.unwrap_i32() != 0);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_rs_components_EditFn<const K: usize>(data: *mut c_void, user: *mut c_void, row: u64, column: *mut c_void, column_len: usize, text: *mut c_void, len: usize) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"components_EditFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(row as i64), Val::I32(e.out(column as *const c_void, (column_len as usize) * 1, 1) as i32), Val::I64(column_len as i64), Val::I32(e.out(text as *const c_void, (len as usize) * 1, 1) as i32), Val::I64(len as i64)];
        let r = e.call("zgx_guest_rs_components_EditFn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_components_RowFn<const K: usize>(data: *mut c_void, user: *mut c_void, row: u64) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"components_RowFn\0") else { return };
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(row as i64)];
        let Some(_entered) = enter(plugin, Some(("zgx_guest_rs_components_RowFn", &args))) else { return };
        let mut e = Edge::new(store(plugin));
        let r = e.call("zgx_guest_rs_components_RowFn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_components_TextFn<const K: usize>(data: *mut c_void, user: *mut c_void, text: *mut c_void, len: usize) -> H_zgx_str {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"components_TextFn\0") else { return std::mem::zeroed() };
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let ret = e.room(ptr::null(), 16, 8);
        let args = [Val::I32(f as i32), Val::I32(ret as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out(text as *const c_void, (len as usize) * 1, 1) as i32), Val::I64(len as i64)];
        let r = e.call("zgx_guest_rs_components_TextFn", &args, 0);
        let back = g_zgx_str(&mut e, ret);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_rs_components_TreeChildrenFn<const K: usize>(data: *mut c_void, user: *mut c_void, parent: *mut c_void, len: usize, out: *mut c_void, cap: usize) -> i64 {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"components_TreeChildrenFn\0") else { return std::mem::zeroed() };
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let n4 = if out.is_null() { 0 } else { cap as usize };
        let g4 = e.room(ptr::null(), n4 * 40, 8);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out(parent as *const c_void, (len as usize) * 1, 1) as i32), Val::I64(len as i64), Val::I32(g4 as i32), Val::I64(cap as i64)];
        let r = e.call("zgx_guest_rs_components_TreeChildrenFn", &args, 1);
        for k in 0..n4 { *(out as *mut H_zgx_tree_item).add(k) = g_zgx_tree_item(&mut e, g4 + k as u32 * 40); }
        let back = r.map_or(0, |v| v.unwrap_i64() as i64);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_rs_containers_CaseTextFn<const K: usize>(data: *mut c_void, user: *mut c_void, text: *mut c_void, out: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"containers_CaseTextFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let n3 = if out.is_null() { 0 } else { 1 };
        let g3 = e.room(ptr::null(), n3 * 48, 8);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out_with(text as *const c_void, 1, 16, 8, |e, v: &H_zgx_str, at| h_zgx_str(e, v, at)) as i32), Val::I32(g3 as i32)];
        let r = e.call("zgx_guest_rs_containers_CaseTextFn", &args, 0);
        for k in 0..n3 { *(out as *mut H_zgx_tree).add(k) = g_zgx_tree(&mut e, g3 + k as u32 * 48); }
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_containers_EstimateFn<const K: usize>(data: *mut c_void, user: *mut c_void, index: u64, key_: u64, width: f32) -> f32 {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"containers_EstimateFn\0") else { return std::mem::zeroed() };
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(index as i64), Val::I64(key_ as i64), Val::F32(width.to_bits())];
        let r = e.call("zgx_guest_rs_containers_EstimateFn", &args, 1);
        let back = r.map_or(0., |v| v.unwrap_f32());
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_rs_containers_HeightsFn<const K: usize>(data: *mut c_void, user: *mut c_void, count: u64, out: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"containers_HeightsFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let n3 = if out.is_null() { 0 } else { count as usize };
        let g3 = e.out(out, n3 * 4, 4);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(count as i64), Val::I32(g3 as i32)];
        let r = e.call("zgx_guest_rs_containers_HeightsFn", &args, 0);
        e.copy_out(g3, out, n3 * 4);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_containers_StickyFn<const K: usize>(data: *mut c_void, user: *mut c_void, count: u64, out: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"containers_StickyFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let n3 = if out.is_null() { 0 } else { count as usize };
        let g3 = e.out(out, n3 * 1, 1);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(count as i64), Val::I32(g3 as i32)];
        let r = e.call("zgx_guest_rs_containers_StickyFn", &args, 0);
        e.copy_out(g3, out, n3 * 1);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_containers_ThemeFn<const K: usize>(data: *mut c_void, user: *mut c_void) -> *mut c_void {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"containers_ThemeFn\0") else { return std::mem::zeroed() };
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32)];
        let r = e.call("zgx_guest_rs_containers_ThemeFn", &args, 1);
        let back = e.handle(r.map_or(0, |v| v.unwrap_i32() as u32));
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_rs_controls_ChangedFn<const K: usize>(data: *mut c_void, user: *mut c_void, number: f64, text: H_zgx_str) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"controls_ChangedFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let g3 = e.room(ptr::null(), 16, 8);
        h_zgx_str(&mut e, &text, g3);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::F64(number.to_bits()), Val::I32(g3 as i32)];
        let r = e.call("zgx_guest_rs_controls_ChangedFn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_controls_ItemsFn<const K: usize>(data: *mut c_void, user: *mut c_void, out: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"controls_ItemsFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.hold(out) as i32)];
        let r = e.call("zgx_guest_rs_controls_ItemsFn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_controls_MovedFn<const K: usize>(data: *mut c_void, user: *mut c_void, word: u64, strip: H_zgx_str) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"controls_MovedFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let g3 = e.room(ptr::null(), 16, 8);
        h_zgx_str(&mut e, &strip, g3);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(word as i64), Val::I32(g3 as i32)];
        let r = e.call("zgx_guest_rs_controls_MovedFn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_controls_SelectFn<const K: usize>(data: *mut c_void, user: *mut c_void, out: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"controls_SelectFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.hold(out) as i32)];
        let r = e.call("zgx_guest_rs_controls_SelectFn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_controls_TabLabelFn<const K: usize>(data: *mut c_void, user: *mut c_void, word: u64, out: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"controls_TabLabelFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(word as i64), Val::I32(e.hold(out) as i32)];
        let r = e.call("zgx_guest_rs_controls_TabLabelFn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_editing_AtomHoverFn<const K: usize>(data: *mut c_void, user: *mut c_void, atom: *mut c_void, text: H_zgx_str, area: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"editing_AtomHoverFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let g3 = e.room(ptr::null(), 16, 8);
        h_zgx_str(&mut e, &text, g3);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out_with(atom as *const c_void, 1, 96, 8, |e, v: &H_rs_RawAtom, at| h_rs_RawAtom(e, v, at)) as i32), Val::I32(g3 as i32), Val::I32(e.out(area as *const c_void, (1) * 16, 4) as i32)];
        let r = e.call("zgx_guest_rs_editing_AtomHoverFn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_editing_AtomPressFn<const K: usize>(data: *mut c_void, user: *mut c_void, atom: *mut c_void, text: H_zgx_str, x: f32, y: f32) -> bool {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"editing_AtomPressFn\0") else { return std::mem::zeroed() };
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let g3 = e.room(ptr::null(), 16, 8);
        h_zgx_str(&mut e, &text, g3);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out_with(atom as *const c_void, 1, 96, 8, |e, v: &H_rs_RawAtom, at| h_rs_RawAtom(e, v, at)) as i32), Val::I32(g3 as i32), Val::F32(x.to_bits()), Val::F32(y.to_bits())];
        let r = e.call("zgx_guest_rs_editing_AtomPressFn", &args, 1);
        let back = r.map_or(false, |v| v.unwrap_i32() != 0);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_rs_editing_AtomsFn<const K: usize>(data: *mut c_void, user: *mut c_void, text: H_zgx_str, now: *mut c_void, now_len: usize, atoms: *mut c_void, len: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"editing_AtomsFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let g2 = e.room(ptr::null(), 16, 8);
        h_zgx_str(&mut e, &text, g2);
        let g5 = e.room(ptr::null(), 4, 4);
        let g6 = e.room(ptr::null(), 8, 8);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(g2 as i32), Val::I32(e.out_with(now as *const c_void, now_len as usize, 96, 8, |e, v: &H_rs_RawAtom, at| h_rs_RawAtom(e, v, at)) as i32), Val::I64(now_len as i64), Val::I32(g5 as i32), Val::I32(g6 as i32)];
        let r = e.call("zgx_guest_rs_editing_AtomsFn", &args, 0);
        if !atoms.is_null() { *(atoms as *mut *mut c_void) = e.array(e.rd::<u32>(g5), e.rd::<u64>(g6) as usize, 96, |e, at| g_rs_RawAtom(e, at)); }
        if !len.is_null() { *(len as *mut usize) = e.rd::<u64>(g6) as usize; }
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_editing_AtomsToldFn<const K: usize>(data: *mut c_void, user: *mut c_void, reason: H_zgx_str, atoms: *mut c_void, atoms_len: usize, added: *mut c_void, added_len: usize, lost: *mut c_void, lost_len: usize) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"editing_AtomsToldFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let g2 = e.room(ptr::null(), 16, 8);
        h_zgx_str(&mut e, &reason, g2);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(g2 as i32), Val::I32(e.out_with(atoms as *const c_void, atoms_len as usize, 96, 8, |e, v: &H_rs_RawAtom, at| h_rs_RawAtom(e, v, at)) as i32), Val::I64(atoms_len as i64), Val::I32(e.out_with(added as *const c_void, added_len as usize, 96, 8, |e, v: &H_rs_RawAtom, at| h_rs_RawAtom(e, v, at)) as i32), Val::I64(added_len as i64), Val::I32(e.out_with(lost as *const c_void, lost_len as usize, 112, 8, |e, v: &H_rs_RawLostAtom, at| h_rs_RawLostAtom(e, v, at)) as i32), Val::I64(lost_len as i64)];
        let r = e.call("zgx_guest_rs_editing_AtomsToldFn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_editing_CaretFn<const K: usize>(data: *mut c_void, user: *mut c_void, line: u64, column: u64, anchor: u64, focus: u64) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"editing_CaretFn\0") else { return };
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(line as i64), Val::I64(column as i64), Val::I64(anchor as i64), Val::I64(focus as i64)];
        let Some(_entered) = enter(plugin, Some(("zgx_guest_rs_editing_CaretFn", &args))) else { return };
        let mut e = Edge::new(store(plugin));
        let r = e.call("zgx_guest_rs_editing_CaretFn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_editing_HighlightFn<const K: usize>(data: *mut c_void, user: *mut c_void, line: H_zgx_str, state: u32, spans: *mut c_void, len: *mut c_void) -> u32 {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"editing_HighlightFn\0") else { return std::mem::zeroed() };
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let g2 = e.room(ptr::null(), 16, 8);
        h_zgx_str(&mut e, &line, g2);
        let g4 = e.room(ptr::null(), 4, 4);
        let g5 = e.room(ptr::null(), 8, 8);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(g2 as i32), Val::I32(state as i32), Val::I32(g4 as i32), Val::I32(g5 as i32)];
        let r = e.call("zgx_guest_rs_editing_HighlightFn", &args, 1);
        if !spans.is_null() { *(spans as *mut *mut c_void) = e.ptr(e.rd::<u32>(g4)); }
        if !len.is_null() { *(len as *mut usize) = e.rd::<u64>(g5) as usize; }
        let back = r.map_or(0, |v| v.unwrap_i32() as u32);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_rs_editing_LineInsetFn<const K: usize>(data: *mut c_void, user: *mut c_void, index: u64, line: H_zgx_str, state: u32, out: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"editing_LineInsetFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let g3 = e.room(ptr::null(), 16, 8);
        h_zgx_str(&mut e, &line, g3);
        let n5 = if out.is_null() { 0 } else { 1 };
        let g5 = e.out(out, n5 * 32, 8);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(index as i64), Val::I32(g3 as i32), Val::I32(state as i32), Val::I32(g5 as i32)];
        let r = e.call("zgx_guest_rs_editing_LineInsetFn", &args, 0);
        e.copy_out(g5, out, n5 * 32);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_editing_LineMarksFn<const K: usize>(data: *mut c_void, user: *mut c_void, index: u64, line: H_zgx_str, state: u32, marks: *mut c_void, len: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"editing_LineMarksFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let g3 = e.room(ptr::null(), 16, 8);
        h_zgx_str(&mut e, &line, g3);
        let g5 = e.room(ptr::null(), 4, 4);
        let g6 = e.room(ptr::null(), 8, 8);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(index as i64), Val::I32(g3 as i32), Val::I32(state as i32), Val::I32(g5 as i32), Val::I32(g6 as i32)];
        let r = e.call("zgx_guest_rs_editing_LineMarksFn", &args, 0);
        if !marks.is_null() { *(marks as *mut *mut c_void) = e.array(e.rd::<u32>(g5), e.rd::<u64>(g6) as usize, 64, |e, at| g_rs_RawLineMark(e, at)); }
        if !len.is_null() { *(len as *mut usize) = e.rd::<u64>(g6) as usize; }
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_editing_RangesFn<const K: usize>(data: *mut c_void, user: *mut c_void, ranges: *mut c_void, len: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"editing_RangesFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let g2 = e.room(ptr::null(), 4, 4);
        let g3 = e.room(ptr::null(), 8, 8);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(g2 as i32), Val::I32(g3 as i32)];
        let r = e.call("zgx_guest_rs_editing_RangesFn", &args, 0);
        if !ranges.is_null() { *(ranges as *mut *mut c_void) = e.ptr(e.rd::<u32>(g2)); }
        if !len.is_null() { *(len as *mut usize) = e.rd::<u64>(g3) as usize; }
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_editing_TopLineFn<const K: usize>(data: *mut c_void, user: *mut c_void, line: u64) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"editing_TopLineFn\0") else { return };
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(line as i64)];
        let Some(_entered) = enter(plugin, Some(("zgx_guest_rs_editing_TopLineFn", &args))) else { return };
        let mut e = Edge::new(store(plugin));
        let r = e.call("zgx_guest_rs_editing_TopLineFn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_embed_SceneHitFn<const K: usize>(data: *mut c_void, user: *mut c_void, object: u64, hit: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"embed_SceneHitFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(object as i64), Val::I32(e.out(hit as *const c_void, (1) * 16, 4) as i32)];
        let r = e.call("zgx_guest_rs_embed_SceneHitFn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_embed_SceneHoverFn<const K: usize>(data: *mut c_void, user: *mut c_void, object: u64) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"embed_SceneHoverFn\0") else { return };
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(object as i64)];
        let Some(_entered) = enter(plugin, Some(("zgx_guest_rs_embed_SceneHoverFn", &args))) else { return };
        let mut e = Edge::new(store(plugin));
        let r = e.call("zgx_guest_rs_embed_SceneHoverFn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_embed_SceneVecFn<const K: usize>(data: *mut c_void, user: *mut c_void, out: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"embed_SceneVecFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let n2 = if out.is_null() { 0 } else { 1 };
        let g2 = e.out(out, n2 * 12, 4);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(g2 as i32)];
        let r = e.call("zgx_guest_rs_embed_SceneVecFn", &args, 0);
        e.copy_out(g2, out, n2 * 12);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_events_ActionFn<const K: usize>(data: *mut c_void, user: *mut c_void, action: u64) -> bool {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"events_ActionFn\0") else { return std::mem::zeroed() };
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(action as i64)];
        let r = e.call("zgx_guest_rs_events_ActionFn", &args, 1);
        let back = r.map_or(false, |v| v.unwrap_i32() != 0);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_rs_events_CopyFn<const K: usize>(data: *mut c_void, user: *mut c_void, text: *mut c_void, text_len: usize, html: *mut c_void, html_len: usize, out: *mut c_void) -> bool {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"events_CopyFn\0") else { return std::mem::zeroed() };
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out(text as *const c_void, (text_len as usize) * 1, 1) as i32), Val::I64(text_len as i64), Val::I32(e.out(html as *const c_void, (html_len as usize) * 1, 1) as i32), Val::I64(html_len as i64), Val::I32(e.hold(out) as i32)];
        let r = e.call("zgx_guest_rs_events_CopyFn", &args, 1);
        let back = r.map_or(false, |v| v.unwrap_i32() != 0);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_rs_events_DragFn<const K: usize>(data: *mut c_void, user: *mut c_void, payload: *mut c_void) -> bool {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"events_DragFn\0") else { return std::mem::zeroed() };
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let n2 = if payload.is_null() { 0 } else { 1 };
        let g2 = e.out(payload, n2 * 8, 8);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(g2 as i32)];
        let r = e.call("zgx_guest_rs_events_DragFn", &args, 1);
        e.copy_out(g2, payload, n2 * 8);
        let back = r.map_or(false, |v| v.unwrap_i32() != 0);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_rs_events_EventFn<const K: usize>(data: *mut c_void, user: *mut c_void, event: *mut c_void) -> bool {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"events_EventFn\0") else { return std::mem::zeroed() };
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out_with(event as *const c_void, 1, 80, 8, |e, v: &H_zgx_event, at| h_zgx_event(e, v, at)) as i32)];
        let r = e.call("zgx_guest_rs_events_EventFn", &args, 1);
        let back = r.map_or(false, |v| v.unwrap_i32() != 0);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_rs_events_ExportFn<const K: usize>(data: *mut c_void, user: *mut c_void, payload: u64, out: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"events_ExportFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(payload as i64), Val::I32(e.hold(out) as i32)];
        let r = e.call("zgx_guest_rs_events_ExportFn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_events_FilesFn<const K: usize>(data: *mut c_void, user: *mut c_void, paths: *mut c_void, count: usize, at_: *mut c_void) -> bool {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"events_FilesFn\0") else { return std::mem::zeroed() };
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out_with(paths as *const c_void, count as usize, 16, 8, |e, v: &H_zgx_str, at| h_zgx_str(e, v, at)) as i32), Val::I64(count as i64), Val::I32(e.out(at_ as *const c_void, (1) * 36, 4) as i32)];
        let r = e.call("zgx_guest_rs_events_FilesFn", &args, 1);
        let back = r.map_or(false, |v| v.unwrap_i32() != 0);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_rs_events_PasteFn<const K: usize>(data: *mut c_void, user: *mut c_void, text: *mut c_void, len: usize, has_text: bool) -> bool {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"events_PasteFn\0") else { return std::mem::zeroed() };
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out(text as *const c_void, (len as usize) * 1, 1) as i32), Val::I64(len as i64), Val::I32(has_text as i32)];
        let r = e.call("zgx_guest_rs_events_PasteFn", &args, 1);
        let back = r.map_or(false, |v| v.unwrap_i32() != 0);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_rs_events_PayloadFn<const K: usize>(data: *mut c_void, user: *mut c_void, payload: u64, at_: *mut c_void) -> bool {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"events_PayloadFn\0") else { return std::mem::zeroed() };
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(payload as i64), Val::I32(e.out(at_ as *const c_void, (1) * 36, 4) as i32)];
        let r = e.call("zgx_guest_rs_events_PayloadFn", &args, 1);
        let back = r.map_or(false, |v| v.unwrap_i32() != 0);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_rs_media_BitmapFn<const K: usize>(data: *mut c_void, user: *mut c_void) -> *mut c_void {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"media_BitmapFn\0") else { return std::mem::zeroed() };
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32)];
        let r = e.call("zgx_guest_rs_media_BitmapFn", &args, 1);
        let back = e.handle(r.map_or(0, |v| v.unwrap_i32() as u32));
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_rs_media_DrawFn<const K: usize>(data: *mut c_void, user: *mut c_void, drawing: *mut c_void, w: f32, h_: f32) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"media_DrawFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.hold(drawing) as i32), Val::F32(w.to_bits()), Val::F32(h_.to_bits())];
        let r = e.call("zgx_guest_rs_media_DrawFn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_media_FxFn<const K: usize>(data: *mut c_void, user: *mut c_void) -> *mut c_void {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"media_FxFn\0") else { return std::mem::zeroed() };
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32)];
        let r = e.call("zgx_guest_rs_media_FxFn", &args, 1);
        let back = e.handle(r.map_or(0, |v| v.unwrap_i32() as u32));
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_rs_media_ItemDrawFn<const K: usize>(data: *mut c_void, user: *mut c_void, drawing: *mut c_void, key_: u64, index: u64, w: f32, h_: f32) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"media_ItemDrawFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.hold(drawing) as i32), Val::I64(key_ as i64), Val::I64(index as i64), Val::F32(w.to_bits()), Val::F32(h_.to_bits())];
        let r = e.call("zgx_guest_rs_media_ItemDrawFn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_media_ParamsFn<const K: usize>(data: *mut c_void, user: *mut c_void, out: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"media_ParamsFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let n2 = if out.is_null() { 0 } else { 16 };
        let g2 = e.out(out, n2 * 4, 4);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(g2 as i32)];
        let r = e.call("zgx_guest_rs_media_ParamsFn", &args, 0);
        e.copy_out(g2, out, n2 * 4);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_media_SizeFn<const K: usize>(data: *mut c_void, user: *mut c_void, w: f32, h_: f32) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"media_SizeFn\0") else { return };
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::F32(w.to_bits()), Val::F32(h_.to_bits())];
        let Some(_entered) = enter(plugin, Some(("zgx_guest_rs_media_SizeFn", &args))) else { return };
        let mut e = Edge::new(store(plugin));
        let r = e.call("zgx_guest_rs_media_SizeFn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_media_ViewFn<const K: usize>(data: *mut c_void, user: *mut c_void, out: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"media_ViewFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let n2 = if out.is_null() { 0 } else { 16 };
        let g2 = e.out(out, n2 * 4, 4);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(g2 as i32)];
        let r = e.call("zgx_guest_rs_media_ViewFn", &args, 0);
        e.copy_out(g2, out, n2 * 4);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_native_Callback<const K: usize>(data: *mut c_void, user: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"native_Callback\0") else { return };
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32)];
        let Some(_entered) = enter(plugin, Some(("zgx_guest_rs_native_Callback", &args))) else { return };
        let mut e = Edge::new(store(plugin));
        let r = e.call("zgx_guest_rs_native_Callback", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_native_KeyedRowFn<const K: usize>(data: *mut c_void, user: *mut c_void, key_: u64, index: u64, at_: *mut c_void, out: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"native_KeyedRowFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let n5 = if out.is_null() { 0 } else { 1 };
        let g5 = e.room(ptr::null(), n5 * 48, 8);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(key_ as i64), Val::I64(index as i64), Val::I32(e.hold(at_) as i32), Val::I32(g5 as i32)];
        let r = e.call("zgx_guest_rs_native_KeyedRowFn", &args, 0);
        for k in 0..n5 { *(out as *mut H_zgx_tree).add(k) = g_zgx_tree(&mut e, g5 + k as u32 * 48); }
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_native_KeysFn<const K: usize>(data: *mut c_void, user: *mut c_void, count: u64, out: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"native_KeysFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let n3 = if out.is_null() { 0 } else { count as usize };
        let g3 = e.out(out, n3 * 8, 8);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(count as i64), Val::I32(g3 as i32)];
        let r = e.call("zgx_guest_rs_native_KeysFn", &args, 0);
        e.copy_out(g3, out, n3 * 8);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_native_RowFn<const K: usize>(data: *mut c_void, user: *mut c_void, index: u64, out: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"native_RowFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let n3 = if out.is_null() { 0 } else { 1 };
        let g3 = e.room(ptr::null(), n3 * 48, 8);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(index as i64), Val::I32(g3 as i32)];
        let r = e.call("zgx_guest_rs_native_RowFn", &args, 0);
        for k in 0..n3 { *(out as *mut H_zgx_tree).add(k) = g_zgx_tree(&mut e, g3 + k as u32 * 48); }
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_native_StyleFn<const K: usize>(data: *mut c_void, user: *mut c_void, out: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"native_StyleFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let n2 = if out.is_null() { 0 } else { 1 };
        let g2 = e.room(ptr::null(), n2 * 32, 8);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(g2 as i32)];
        let r = e.call("zgx_guest_rs_native_StyleFn", &args, 0);
        for k in 0..n2 { *(out as *mut H_zgx_prop).add(k) = g_zgx_prop(&mut e, g2 + k as u32 * 32); }
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_native_SubmitFn<const K: usize>(data: *mut c_void, user: *mut c_void, text: *mut c_void, len: usize) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"native_SubmitFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out(text as *const c_void, (len as usize) * 1, 1) as i32), Val::I64(len as i64)];
        let r = e.call("zgx_guest_rs_native_SubmitFn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_overlays_SpanMenuFn<const K: usize>(data: *mut c_void, user: *mut c_void, at_: *mut c_void, span: i64, href: *mut c_void, href_len: usize, text: *mut c_void, text_len: usize, out: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"overlays_SpanMenuFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let n8 = if out.is_null() { 0 } else { 1 };
        let g8 = e.room(ptr::null(), n8 * 48, 8);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out(at_ as *const c_void, (1) * 16, 4) as i32), Val::I64(span as i64), Val::I32(e.out(href as *const c_void, (href_len as usize) * 1, 1) as i32), Val::I64(href_len as i64), Val::I32(e.out(text as *const c_void, (text_len as usize) * 1, 1) as i32), Val::I64(text_len as i64), Val::I32(g8 as i32)];
        let r = e.call("zgx_guest_rs_overlays_SpanMenuFn", &args, 0);
        for k in 0..n8 { *(out as *mut H_zgx_tree).add(k) = g_zgx_tree(&mut e, g8 + k as u32 * 48); }
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_reactive_FramesFn<const K: usize>(data: *mut c_void, user: *mut c_void, frames: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"reactive_FramesFn\0") else { return };
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out_with(frames as *const c_void, 1, 64, 8, |e, v: &H_zgx_frames, at| h_zgx_frames(e, v, at)) as i32)];
        let r = e.call("zgx_guest_rs_reactive_FramesFn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_rs_text_LinkOpenFn<const K: usize>(data: *mut c_void, user: *mut c_void, url: H_zgx_str) -> bool {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"text_LinkOpenFn\0") else { return std::mem::zeroed() };
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let g2 = e.room(ptr::null(), 16, 8);
        h_zgx_str(&mut e, &url, g2);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(g2 as i32)];
        let r = e.call("zgx_guest_rs_text_LinkOpenFn", &args, 1);
        let back = r.map_or(false, |v| v.unwrap_i32() != 0);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_rs_text_RowTextFn<const K: usize>(data: *mut c_void, user: *mut c_void, index: u64, len: *mut c_void) -> *mut c_void {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"text_RowTextFn\0") else { return std::mem::zeroed() };
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let g3 = e.room(ptr::null(), 8, 8);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(index as i64), Val::I32(g3 as i32)];
        let r = e.call("zgx_guest_rs_text_RowTextFn", &args, 1);
        if !len.is_null() { *(len as *mut usize) = e.rd::<u64>(g3) as usize; }
        let back = e.ptr(r.map_or(0, |v| v.unwrap_i32() as u32));
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_rs_text_SelectionCopyFn<const K: usize>(data: *mut c_void, user: *mut c_void, request: *mut c_void, out: *mut c_void) -> bool {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(f) = resolved::<K>(plugin, f, b"text_SelectionCopyFn\0") else { return std::mem::zeroed() };
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out_with(request as *const c_void, 1, 64, 8, |e, v: &H_rs_RawSelectionCopy, at| h_rs_RawSelectionCopy(e, v, at)) as i32), Val::I32(e.hold(out) as i32)];
        let r = e.call("zgx_guest_rs_text_SelectionCopyFn", &args, 1);
        let back = r.map_or(false, |v| v.unwrap_i32() != 0);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_action_fn<const K: usize>(data: *mut c_void, user: *mut c_void, action: u64) -> bool {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(action as i64)];
        let r = e.call("zgx_guest_zgx_action_fn", &args, 1);
        let back = r.map_or(false, |v| v.unwrap_i32() != 0);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_alpha_fn<const K: usize>(data: *mut c_void, user: *mut c_void, x: u32, y: u32) -> f32 {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(x as i32), Val::I32(y as i32)];
        let r = e.call("zgx_guest_zgx_alpha_fn", &args, 1);
        let back = r.map_or(0., |v| v.unwrap_f32());
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_anime_clip_fn<const K: usize>(animation: *mut c_void, data: *mut c_void, user: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(e.hold(animation) as i32), Val::I32(gd as i32), Val::I32(gu as i32)];
        let r = e.call("zgx_guest_zgx_anime_clip_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_anime_num_fn<const K: usize>(n_: f64, data: *mut c_void, user: *mut c_void) -> f64 {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::F64(n_.to_bits()), Val::I32(gd as i32), Val::I32(gu as i32)];
        let r = e.call("zgx_guest_zgx_anime_num_fn", &args, 1);
        let back = r.map_or(0., |v| v.unwrap_f64());
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_anime_target_fn<const K: usize>(index: u32, count: u32, out: *mut c_void, data: *mut c_void, user: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let n2 = if out.is_null() { 0 } else { 1 };
        let g2 = e.room(ptr::null(), n2 * 48, 8);
        let args = [Val::I32(f as i32), Val::I32(index as i32), Val::I32(count as i32), Val::I32(g2 as i32), Val::I32(gd as i32), Val::I32(gu as i32)];
        let r = e.call("zgx_guest_zgx_anime_target_fn", &args, 0);
        for k in 0..n2 { *(out as *mut H_zgx_anime_value).add(k) = g_zgx_anime_value(&mut e, g2 + k as u32 * 48); }
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_app_event_fn<const K: usize>(data: *mut c_void, user: *mut c_void, kind: u32, urls: *mut c_void, count: usize) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(kind as i32), Val::I32(e.out_with(urls as *const c_void, count as usize, 16, 8, |e, v: &H_zgx_str, at| h_zgx_str(e, v, at)) as i32), Val::I64(count as i64)];
        let r = e.call("zgx_guest_zgx_app_event_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_atoms_fn<const K: usize>(data: *mut c_void, user: *mut c_void, atoms: *mut c_void, len: usize) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out_with(atoms as *const c_void, len as usize, 80, 8, |e, v: &H_zgx_atom, at| h_zgx_atom(e, v, at)) as i32), Val::I64(len as i64)];
        let r = e.call("zgx_guest_zgx_atoms_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_audio_clip_fn<const K: usize>(data: *mut c_void, user: *mut c_void, clip: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out_with(clip as *const c_void, 1, 88, 8, |e, v: &H_zgx_audio_clip, at| h_zgx_audio_clip(e, v, at)) as i32)];
        let r = e.call("zgx_guest_zgx_audio_clip_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_bitmap_fn<const K: usize>(data: *mut c_void, user: *mut c_void, bitmap: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.hold(bitmap) as i32)];
        let r = e.call("zgx_guest_zgx_bitmap_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_build<const K: usize>(data: *mut c_void, user: *mut c_void) -> *mut c_void {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32)];
        let r = e.call("zgx_guest_zgx_build", &args, 1);
        let back = e.handle(r.map_or(0, |v| v.unwrap_i32() as u32));
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_callback<const K: usize>(data: *mut c_void, user: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32)];
        let Some(_entered) = enter(plugin, Some(("zgx_guest_zgx_callback", &args))) else { return };
        let mut e = Edge::new(store(plugin));
        let r = e.call("zgx_guest_zgx_callback", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_cell_fn<const K: usize>(data: *mut c_void, user: *mut c_void, row: u64, column: *mut c_void, column_len: usize) -> H_zgx_str {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let ret = e.room(ptr::null(), 16, 8);
        let args = [Val::I32(f as i32), Val::I32(ret as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(row as i64), Val::I32(e.out(column as *const c_void, (column_len as usize) * 1, 1) as i32), Val::I64(column_len as i64)];
        let r = e.call("zgx_guest_zgx_cell_fn", &args, 0);
        let back = g_zgx_str(&mut e, ret);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_changed_fn<const K: usize>(data: *mut c_void, user: *mut c_void, number: f64, text: H_zgx_str) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let g3 = e.room(ptr::null(), 16, 8);
        h_zgx_str(&mut e, &text, g3);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::F64(number.to_bits()), Val::I32(g3 as i32)];
        let r = e.call("zgx_guest_zgx_changed_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_chunk_fn<const K: usize>(data: *mut c_void, user: *mut c_void, text: H_zgx_str) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let g2 = e.room(ptr::null(), 16, 8);
        h_zgx_str(&mut e, &text, g2);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(g2 as i32)];
        let r = e.call("zgx_guest_zgx_chunk_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_clipboard_read_fn<const K: usize>(data: *mut c_void, user: *mut c_void, request: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.hold(request) as i32)];
        let r = e.call("zgx_guest_zgx_clipboard_read_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_close_fn<const K: usize>(data: *mut c_void, user: *mut c_void) -> bool {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32)];
        let r = e.call("zgx_guest_zgx_close_fn", &args, 1);
        let back = r.map_or(false, |v| v.unwrap_i32() != 0);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_columns_fn<const K: usize>(data: *mut c_void, user: *mut c_void, columns: *mut c_void, len: usize) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out_with(columns as *const c_void, len as usize, 48, 8, |e, v: &H_zgx_grid_column, at| h_zgx_grid_column(e, v, at)) as i32), Val::I64(len as i64)];
        let r = e.call("zgx_guest_zgx_columns_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_composition_fn<const K: usize>(data: *mut c_void, user: *mut c_void, c: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out_with(c as *const c_void, 1, 88, 8, |e, v: &H_zgx_composition_info, at| h_zgx_composition_info(e, v, at)) as i32)];
        let r = e.call("zgx_guest_zgx_composition_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_compute_bool<const K: usize>(data: *mut c_void, user: *mut c_void) -> bool {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32)];
        let r = e.call("zgx_guest_zgx_compute_bool", &args, 1);
        let back = r.map_or(false, |v| v.unwrap_i32() != 0);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_compute_int<const K: usize>(data: *mut c_void, user: *mut c_void) -> i64 {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32)];
        let r = e.call("zgx_guest_zgx_compute_int", &args, 1);
        let back = r.map_or(0, |v| v.unwrap_i64() as i64);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_compute_num<const K: usize>(data: *mut c_void, user: *mut c_void) -> f64 {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32)];
        let r = e.call("zgx_guest_zgx_compute_num", &args, 1);
        let back = r.map_or(0., |v| v.unwrap_f64());
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_compute_text<const K: usize>(data: *mut c_void, user: *mut c_void, out: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let n2 = if out.is_null() { 0 } else { 1 };
        let g2 = e.room(ptr::null(), n2 * 32, 8);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(g2 as i32)];
        let r = e.call("zgx_guest_zgx_compute_text", &args, 0);
        for k in 0..n2 { *(out as *mut H_zgx_prop).add(k) = g_zgx_prop(&mut e, g2 + k as u32 * 32); }
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_copy_fn<const K: usize>(data: *mut c_void, user: *mut c_void, text: *mut c_void, text_len: usize, html: *mut c_void, html_len: usize, out: *mut c_void) -> bool {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out(text as *const c_void, (text_len as usize) * 1, 1) as i32), Val::I64(text_len as i64), Val::I32(e.out(html as *const c_void, (html_len as usize) * 1, 1) as i32), Val::I64(html_len as i64), Val::I32(e.hold(out) as i32)];
        let r = e.call("zgx_guest_zgx_copy_fn", &args, 1);
        let back = r.map_or(false, |v| v.unwrap_i32() != 0);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_cue_fn<const K: usize>(data: *mut c_void, user: *mut c_void, start: f64, end: f64, text: *mut c_void, len: usize) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::F64(start.to_bits()), Val::F64(end.to_bits()), Val::I32(e.out(text as *const c_void, (len as usize) * 1, 1) as i32), Val::I64(len as i64)];
        let r = e.call("zgx_guest_zgx_cue_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_day_fn<const K: usize>(data: *mut c_void, user: *mut c_void, day: *mut c_void, len: usize, weekday: u32) -> bool {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out(day as *const c_void, (len as usize) * 1, 1) as i32), Val::I64(len as i64), Val::I32(weekday as i32)];
        let r = e.call("zgx_guest_zgx_day_fn", &args, 1);
        let back = r.map_or(false, |v| v.unwrap_i32() != 0);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_day_text_fn<const K: usize>(data: *mut c_void, user: *mut c_void, day: *mut c_void, len: usize) -> H_zgx_str {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let ret = e.room(ptr::null(), 16, 8);
        let args = [Val::I32(f as i32), Val::I32(ret as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out(day as *const c_void, (len as usize) * 1, 1) as i32), Val::I64(len as i64)];
        let r = e.call("zgx_guest_zgx_day_text_fn", &args, 0);
        let back = g_zgx_str(&mut e, ret);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_displays_fn<const K: usize>(data: *mut c_void, user: *mut c_void, at_: *mut c_void, count: usize) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out_with(at_ as *const c_void, count as usize, 64, 8, |e, v: &H_zgx_display, at| h_zgx_display(e, v, at)) as i32), Val::I64(count as i64)];
        let r = e.call("zgx_guest_zgx_displays_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_done_fn<const K: usize>(data: *mut c_void, user: *mut c_void, ok: bool) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(ok as i32)];
        let Some(_entered) = enter(plugin, Some(("zgx_guest_zgx_done_fn", &args))) else { return };
        let mut e = Edge::new(store(plugin));
        let r = e.call("zgx_guest_zgx_done_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_download_fn<const K: usize>(data: *mut c_void, user: *mut c_void, request: *mut c_void, url: H_zgx_str, name: H_zgx_str, mime: H_zgx_str) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let g3 = e.room(ptr::null(), 16, 8);
        h_zgx_str(&mut e, &url, g3);
        let g4 = e.room(ptr::null(), 16, 8);
        h_zgx_str(&mut e, &name, g4);
        let g5 = e.room(ptr::null(), 16, 8);
        h_zgx_str(&mut e, &mime, g5);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.hold(request) as i32), Val::I32(g3 as i32), Val::I32(g4 as i32), Val::I32(g5 as i32)];
        let r = e.call("zgx_guest_zgx_download_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_download_status_fn<const K: usize>(data: *mut c_void, user: *mut c_void, state: u32, received: u64, total: i64, error: H_zgx_str) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let g5 = e.room(ptr::null(), 16, 8);
        h_zgx_str(&mut e, &error, g5);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(state as i32), Val::I64(received as i64), Val::I64(total as i64), Val::I32(g5 as i32)];
        let r = e.call("zgx_guest_zgx_download_status_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_drag_fn<const K: usize>(data: *mut c_void, user: *mut c_void, payload: *mut c_void) -> bool {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let n2 = if payload.is_null() { 0 } else { 1 };
        let g2 = e.out(payload, n2 * 8, 8);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(g2 as i32)];
        let r = e.call("zgx_guest_zgx_drag_fn", &args, 1);
        e.copy_out(g2, payload, n2 * 8);
        let back = r.map_or(false, |v| v.unwrap_i32() != 0);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_draggable_fn<const K: usize>(draggable: *mut c_void, data: *mut c_void, user: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(e.hold(draggable) as i32), Val::I32(gd as i32), Val::I32(gu as i32)];
        let r = e.call("zgx_guest_zgx_draggable_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_draw_fn<const K: usize>(data: *mut c_void, user: *mut c_void, drawing: *mut c_void, w: f32, h_: f32) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.hold(drawing) as i32), Val::F32(w.to_bits()), Val::F32(h_.to_bits())];
        let r = e.call("zgx_guest_zgx_draw_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_ease_fn<const K: usize>(data: *mut c_void, x: f64) -> f64 {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, ptr::null_mut());
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::F64(x.to_bits())];
        let r = e.call("zgx_guest_zgx_ease_fn", &args, 1);
        let back = r.map_or(0., |v| v.unwrap_f64());
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_edit_fn<const K: usize>(data: *mut c_void, user: *mut c_void, row: u64, column: *mut c_void, column_len: usize, text: *mut c_void, len: usize) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(row as i64), Val::I32(e.out(column as *const c_void, (column_len as usize) * 1, 1) as i32), Val::I64(column_len as i64), Val::I32(e.out(text as *const c_void, (len as usize) * 1, 1) as i32), Val::I64(len as i64)];
        let r = e.call("zgx_guest_zgx_edit_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_effect_prepare_fn<const K: usize>(data: *mut c_void, user: *mut c_void, rate: u32, channels: u32, max_block: usize) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(rate as i32), Val::I32(channels as i32), Val::I64(max_block as i64)];
        let Some(_entered) = enter(plugin, Some(("zgx_guest_zgx_effect_prepare_fn", &args))) else { return };
        let mut e = Edge::new(store(plugin));
        let r = e.call("zgx_guest_zgx_effect_prepare_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_effect_process_fn<const K: usize>(data: *mut c_void, user: *mut c_void, block: *mut c_void, len: usize, context: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let n2 = if block.is_null() { 0 } else { len as usize };
        let g2 = e.out(block, n2 * 4, 4);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(g2 as i32), Val::I64(len as i64), Val::I32(e.hold(context) as i32)];
        let r = e.call("zgx_guest_zgx_effect_process_fn", &args, 0);
        e.copy_out(g2, block, n2 * 4);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_effect_tail_fn<const K: usize>(data: *mut c_void, user: *mut c_void) -> f64 {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32)];
        let r = e.call("zgx_guest_zgx_effect_tail_fn", &args, 1);
        let back = r.map_or(0., |v| v.unwrap_f64());
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_event_fn<const K: usize>(data: *mut c_void, user: *mut c_void, event: *mut c_void) -> bool {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out_with(event as *const c_void, 1, 80, 8, |e, v: &H_zgx_event, at| h_zgx_event(e, v, at)) as i32)];
        let r = e.call("zgx_guest_zgx_event_fn", &args, 1);
        let back = r.map_or(false, |v| v.unwrap_i32() != 0);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_export_fn<const K: usize>(data: *mut c_void, user: *mut c_void, payload: u64, out: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(payload as i64), Val::I32(e.hold(out) as i32)];
        let r = e.call("zgx_guest_zgx_export_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_falloff_fn<const K: usize>(data: *mut c_void, user: *mut c_void, distance: f32) -> f32 {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::F32(distance.to_bits())];
        let r = e.call("zgx_guest_zgx_falloff_fn", &args, 1);
        let back = r.map_or(0., |v| v.unwrap_f32());
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_fetched_fn<const K: usize>(data: *mut c_void, user: *mut c_void, response: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out_with(response as *const c_void, 1, 48, 8, |e, v: &H_zgx_response, at| h_zgx_response(e, v, at)) as i32)];
        let r = e.call("zgx_guest_zgx_fetched_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_files_fn<const K: usize>(data: *mut c_void, user: *mut c_void, paths: *mut c_void, count: usize, at_: *mut c_void) -> bool {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out_with(paths as *const c_void, count as usize, 16, 8, |e, v: &H_zgx_str, at| h_zgx_str(e, v, at)) as i32), Val::I64(count as i64), Val::I32(e.out(at_ as *const c_void, (1) * 36, 4) as i32)];
        let r = e.call("zgx_guest_zgx_files_fn", &args, 1);
        let back = r.map_or(false, |v| v.unwrap_i32() != 0);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_filter_bool_fn<const K: usize>(data: *mut c_void, user: *mut c_void, value: bool) -> bool {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(value as i32)];
        let r = e.call("zgx_guest_zgx_filter_bool_fn", &args, 1);
        let back = r.map_or(false, |v| v.unwrap_i32() != 0);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_filter_handler_fn<const K: usize>(data: *mut c_void, user: *mut c_void) -> bool {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32)];
        let r = e.call("zgx_guest_zgx_filter_handler_fn", &args, 1);
        let back = r.map_or(false, |v| v.unwrap_i32() != 0);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_filter_items_fn<const K: usize>(data: *mut c_void, user: *mut c_void, words: *mut c_void, n_: usize, out: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out(words as *const c_void, (n_ as usize) * 8, 8) as i32), Val::I64(n_ as i64), Val::I32(e.hold(out) as i32)];
        let r = e.call("zgx_guest_zgx_filter_items_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_filter_number_fn<const K: usize>(data: *mut c_void, user: *mut c_void, value: f64) -> f64 {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::F64(value.to_bits())];
        let r = e.call("zgx_guest_zgx_filter_number_fn", &args, 1);
        let back = r.map_or(0., |v| v.unwrap_f64());
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_filter_text_fn<const K: usize>(data: *mut c_void, user: *mut c_void, text: *mut c_void, len: usize, out: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out(text as *const c_void, (len as usize) * 1, 1) as i32), Val::I64(len as i64), Val::I32(e.hold(out) as i32)];
        let r = e.call("zgx_guest_zgx_filter_text_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_frames_fn<const K: usize>(data: *mut c_void, user: *mut c_void, frames: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out_with(frames as *const c_void, 1, 64, 8, |e, v: &H_zgx_frames, at| h_zgx_frames(e, v, at)) as i32)];
        let r = e.call("zgx_guest_zgx_frames_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_free<const K: usize>(data: *mut c_void, user: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32)];
        let Some(_entered) = enter(plugin, Some(("zgx_guest_zgx_free", &args))) else { return };
        let mut e = Edge::new(store(plugin));
        let r = e.call("zgx_guest_zgx_free", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_fx_fn<const K: usize>(data: *mut c_void, user: *mut c_void) -> *mut c_void {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32)];
        let r = e.call("zgx_guest_zgx_fx_fn", &args, 1);
        let back = e.handle(r.map_or(0, |v| v.unwrap_i32() as u32));
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_gpu_frame_fn<const K: usize>(data: *mut c_void, user: *mut c_void, frame: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out_with(frame as *const c_void, 1, 64, 8, |e, v: &H_zgx_gpu_frame, at| h_zgx_gpu_frame(e, v, at)) as i32)];
        let r = e.call("zgx_guest_zgx_gpu_frame_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_gpu_free_fn<const K: usize>(data: *mut c_void, user: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32)];
        let Some(_entered) = enter(plugin, Some(("zgx_guest_zgx_gpu_free_fn", &args))) else { return };
        let mut e = Edge::new(store(plugin));
        let r = e.call("zgx_guest_zgx_gpu_free_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_grid_row_fn<const K: usize>(data: *mut c_void, user: *mut c_void, row: u64) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(row as i64)];
        let Some(_entered) = enter(plugin, Some(("zgx_guest_zgx_grid_row_fn", &args))) else { return };
        let mut e = Edge::new(store(plugin));
        let r = e.call("zgx_guest_zgx_grid_row_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_history_fn<const K: usize>(data: *mut c_void, user: *mut c_void, url: H_zgx_str, title: H_zgx_str) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let g2 = e.room(ptr::null(), 16, 8);
        h_zgx_str(&mut e, &url, g2);
        let g3 = e.room(ptr::null(), 16, 8);
        h_zgx_str(&mut e, &title, g3);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(g2 as i32), Val::I32(g3 as i32)];
        let r = e.call("zgx_guest_zgx_history_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_issue_fn<const K: usize>(data: *mut c_void, user: *mut c_void, kind: u32, at_: *mut c_void, len: usize) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(kind as i32), Val::I32(e.out(at_ as *const c_void, (len as usize) * 1, 1) as i32), Val::I64(len as i64)];
        let r = e.call("zgx_guest_zgx_issue_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_item_build<const K: usize>(data: *mut c_void, user: *mut c_void, key_: u64, window: u64) -> *mut c_void {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(key_ as i64), Val::I64(window as i64)];
        let r = e.call("zgx_guest_zgx_item_build", &args, 1);
        let back = e.handle(r.map_or(0, |v| v.unwrap_i32() as u32));
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_item_closed<const K: usize>(data: *mut c_void, user: *mut c_void, key_: u64) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(key_ as i64)];
        let Some(_entered) = enter(plugin, Some(("zgx_guest_zgx_item_closed", &args))) else { return };
        let mut e = Edge::new(store(plugin));
        let r = e.call("zgx_guest_zgx_item_closed", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_item_draw_fn<const K: usize>(data: *mut c_void, user: *mut c_void, drawing: *mut c_void, key_: u64, index: u64, w: f32, h_: f32) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.hold(drawing) as i32), Val::I64(key_ as i64), Val::I64(index as i64), Val::F32(w.to_bits()), Val::F32(h_.to_bits())];
        let r = e.call("zgx_guest_zgx_item_draw_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_item_options<const K: usize>(data: *mut c_void, user: *mut c_void, key_: u64, out: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let n3 = if out.is_null() { 0 } else { 1 };
        let g3 = e.room(ptr::null(), n3 * 184, 8);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(key_ as i64), Val::I32(g3 as i32)];
        let r = e.call("zgx_guest_zgx_item_options", &args, 0);
        for k in 0..n3 { *(out as *mut H_zgx_window_options).add(k) = g_zgx_window_options(&mut e, g3 + k as u32 * 184); }
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_items_fn<const K: usize>(data: *mut c_void, user: *mut c_void, out: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.hold(out) as i32)];
        let r = e.call("zgx_guest_zgx_items_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_keyed_row<const K: usize>(data: *mut c_void, user: *mut c_void, key_: u64, index: u64, at_: *mut c_void, out: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let n5 = if out.is_null() { 0 } else { 1 };
        let g5 = e.room(ptr::null(), n5 * 48, 8);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(key_ as i64), Val::I64(index as i64), Val::I32(e.hold(at_) as i32), Val::I32(g5 as i32)];
        let r = e.call("zgx_guest_zgx_keyed_row", &args, 0);
        for k in 0..n5 { *(out as *mut H_zgx_tree).add(k) = g_zgx_tree(&mut e, g5 + k as u32 * 48); }
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_keys<const K: usize>(data: *mut c_void, user: *mut c_void, count: u64, out: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let n3 = if out.is_null() { 0 } else { count as usize };
        let g3 = e.out(out, n3 * 8, 8);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(count as i64), Val::I32(g3 as i32)];
        let r = e.call("zgx_guest_zgx_keys", &args, 0);
        e.copy_out(g3, out, n3 * 8);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_media_text_fn<const K: usize>(data: *mut c_void, user: *mut c_void, at_: *mut c_void, len: usize) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out(at_ as *const c_void, (len as usize) * 1, 1) as i32), Val::I64(len as i64)];
        let r = e.call("zgx_guest_zgx_media_text_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_menu_action_fn<const K: usize>(data: *mut c_void, user: *mut c_void, action: *mut c_void, len: usize) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out(action as *const c_void, (len as usize) * 1, 1) as i32), Val::I64(len as i64)];
        let r = e.call("zgx_guest_zgx_menu_action_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_moved_fn<const K: usize>(data: *mut c_void, user: *mut c_void, word: u64, strip: H_zgx_str) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let g3 = e.room(ptr::null(), 16, 8);
        h_zgx_str(&mut e, &strip, g3);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(word as i64), Val::I32(g3 as i32)];
        let r = e.call("zgx_guest_zgx_moved_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_navigation_fn<const K: usize>(data: *mut c_void, user: *mut c_void, url: H_zgx_str, main_frame: bool, kind: u32, source: H_zgx_str) -> bool {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let g2 = e.room(ptr::null(), 16, 8);
        h_zgx_str(&mut e, &url, g2);
        let g5 = e.room(ptr::null(), 16, 8);
        h_zgx_str(&mut e, &source, g5);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(g2 as i32), Val::I32(main_frame as i32), Val::I32(kind as i32), Val::I32(g5 as i32)];
        let r = e.call("zgx_guest_zgx_navigation_fn", &args, 1);
        let back = r.map_or(false, |v| v.unwrap_i32() != 0);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_notified_fn<const K: usize>(data: *mut c_void, user: *mut c_void, outcome: u32, why: *mut c_void, why_len: usize) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(outcome as i32), Val::I32(e.out(why as *const c_void, (why_len as usize) * 1, 1) as i32), Val::I64(why_len as i64)];
        let r = e.call("zgx_guest_zgx_notified_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_open_fn<const K: usize>(data: *mut c_void, user: *mut c_void, files: *mut c_void, file_count: usize, urls: *mut c_void, url_count: usize) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out_with(files as *const c_void, file_count as usize, 16, 8, |e, v: &H_zgx_str, at| h_zgx_str(e, v, at)) as i32), Val::I64(file_count as i64), Val::I32(e.out_with(urls as *const c_void, url_count as usize, 16, 8, |e, v: &H_zgx_str, at| h_zgx_str(e, v, at)) as i32), Val::I64(url_count as i64)];
        let r = e.call("zgx_guest_zgx_open_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_paste_fn<const K: usize>(data: *mut c_void, user: *mut c_void, text: *mut c_void, len: usize, has_text: bool) -> bool {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out(text as *const c_void, (len as usize) * 1, 1) as i32), Val::I64(len as i64), Val::I32(has_text as i32)];
        let r = e.call("zgx_guest_zgx_paste_fn", &args, 1);
        let back = r.map_or(false, |v| v.unwrap_i32() != 0);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_paths_fn<const K: usize>(data: *mut c_void, user: *mut c_void, paths: *mut c_void, count: usize, error: *mut c_void, error_len: usize) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out_with(paths as *const c_void, count as usize, 16, 8, |e, v: &H_zgx_str, at| h_zgx_str(e, v, at)) as i32), Val::I64(count as i64), Val::I32(e.out(error as *const c_void, (error_len as usize) * 1, 1) as i32), Val::I64(error_len as i64)];
        let r = e.call("zgx_guest_zgx_paths_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_payload_fn<const K: usize>(data: *mut c_void, user: *mut c_void, payload: u64, at_: *mut c_void) -> bool {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(payload as i64), Val::I32(e.out(at_ as *const c_void, (1) * 36, 4) as i32)];
        let r = e.call("zgx_guest_zgx_payload_fn", &args, 1);
        let back = r.map_or(false, |v| v.unwrap_i32() != 0);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_pixels_fn<const K: usize>(data: *mut c_void, user: *mut c_void, width: u32, height: u32, rgba: *mut c_void, len: usize) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(width as i32), Val::I32(height as i32), Val::I32(e.out(rgba as *const c_void, (len as usize) * 1, 1) as i32), Val::I64(len as i64)];
        let r = e.call("zgx_guest_zgx_pixels_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_player_event_fn<const K: usize>(data: *mut c_void, user: *mut c_void, event: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out_with(event as *const c_void, 1, 56, 8, |e, v: &H_zgx_player_event, at| h_zgx_player_event(e, v, at)) as i32)];
        let r = e.call("zgx_guest_zgx_player_event_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_progress_fn<const K: usize>(data: *mut c_void, user: *mut c_void, sent: u64, total: u64) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(sent as i64), Val::I64(total as i64)];
        let Some(_entered) = enter(plugin, Some(("zgx_guest_zgx_progress_fn", &args))) else { return };
        let mut e = Edge::new(store(plugin));
        let r = e.call("zgx_guest_zgx_progress_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_prompt_fn<const K: usize>(data: *mut c_void, user: *mut c_void, answer: u32, at_: *mut c_void, len: usize) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(answer as i32), Val::I32(e.out(at_ as *const c_void, (len as usize) * 1, 1) as i32), Val::I64(len as i64)];
        let r = e.call("zgx_guest_zgx_prompt_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_ref_copy_f<const K: usize>(data: *mut c_void, user: *mut c_void, at_: *mut c_void, len: usize) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out(at_ as *const c_void, (len as usize) * 1, 1) as i32), Val::I64(len as i64)];
        let r = e.call("zgx_guest_zgx_ref_copy_f", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_render_progress_fn<const K: usize>(data: *mut c_void, user: *mut c_void, done: u64, total: u64) -> bool {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(done as i64), Val::I64(total as i64)];
        let r = e.call("zgx_guest_zgx_render_progress_fn", &args, 1);
        let back = r.map_or(false, |v| v.unwrap_i32() != 0);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_reply_fn<const K: usize>(data: *mut c_void, user: *mut c_void, ok: bool, text: H_zgx_str) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let g3 = e.room(ptr::null(), 16, 8);
        h_zgx_str(&mut e, &text, g3);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(ok as i32), Val::I32(g3 as i32)];
        let r = e.call("zgx_guest_zgx_reply_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_resolve_fn<const K: usize>(data: *mut c_void, user: *mut c_void, pid: u32, out: *mut c_void) -> bool {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let n3 = if out.is_null() { 0 } else { 1 };
        let g3 = e.room(ptr::null(), n3 * 112, 8);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(pid as i32), Val::I32(g3 as i32)];
        let r = e.call("zgx_guest_zgx_resolve_fn", &args, 1);
        for k in 0..n3 { *(out as *mut H_zgx_foreground).add(k) = g_zgx_foreground(&mut e, g3 + k as u32 * 112); }
        let back = r.map_or(false, |v| v.unwrap_i32() != 0);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_resolved_fn<const K: usize>(data: *mut c_void, user: *mut c_void, path: H_zgx_str, renewed: H_zgx_str, has_renewed: bool) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let g2 = e.room(ptr::null(), 16, 8);
        h_zgx_str(&mut e, &path, g2);
        let g3 = e.room(ptr::null(), 16, 8);
        h_zgx_str(&mut e, &renewed, g3);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(g2 as i32), Val::I32(g3 as i32), Val::I32(has_renewed as i32)];
        let r = e.call("zgx_guest_zgx_resolved_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_row<const K: usize>(data: *mut c_void, user: *mut c_void, index: u64, out: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let n3 = if out.is_null() { 0 } else { 1 };
        let g3 = e.room(ptr::null(), n3 * 48, 8);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(index as i64), Val::I32(g3 as i32)];
        let r = e.call("zgx_guest_zgx_row", &args, 0);
        for k in 0..n3 { *(out as *mut H_zgx_tree).add(k) = g_zgx_tree(&mut e, g3 + k as u32 * 48); }
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_samples_fn<const K: usize>(data: *mut c_void, user: *mut c_void, at_: *mut c_void, len: usize, channels: u32, rate: u32) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out(at_ as *const c_void, (len as usize) * 4, 4) as i32), Val::I64(len as i64), Val::I32(channels as i32), Val::I32(rate as i32)];
        let r = e.call("zgx_guest_zgx_samples_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_scheme_fn<const K: usize>(data: *mut c_void, user: *mut c_void, request: *mut c_void, responder: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out_with(request as *const c_void, 1, 88, 8, |e, v: &H_zgx_scheme_request, at| h_zgx_scheme_request(e, v, at)) as i32), Val::I32(e.hold(responder) as i32)];
        let r = e.call("zgx_guest_zgx_scheme_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_scope_fn<const K: usize>(scope: *mut c_void, data: *mut c_void, user: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(e.hold(scope) as i32), Val::I32(gd as i32), Val::I32(gu as i32)];
        let r = e.call("zgx_guest_zgx_scope_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_select_fn<const K: usize>(data: *mut c_void, user: *mut c_void, out: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.hold(out) as i32)];
        let r = e.call("zgx_guest_zgx_select_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_server_event_fn<const K: usize>(data: *mut c_void, user: *mut c_void, event: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out_with(event as *const c_void, 1, 56, 8, |e, v: &H_zgx_server_event, at| h_zgx_server_event(e, v, at)) as i32)];
        let r = e.call("zgx_guest_zgx_server_event_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_session_event_fn<const K: usize>(data: *mut c_void, user: *mut c_void, event: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out_with(event as *const c_void, 1, 80, 8, |e, v: &H_zgx_session_event, at| h_zgx_session_event(e, v, at)) as i32)];
        let r = e.call("zgx_guest_zgx_session_event_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_setup<const K: usize>(data: *mut c_void, app: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, ptr::null_mut());
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(e.hold(app) as i32)];
        let r = e.call("zgx_guest_zgx_setup", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_snapshot_fn<const K: usize>(data: *mut c_void, user: *mut c_void, ok: bool, width: u32, height: u32, rgba: *mut c_void, len: usize) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(ok as i32), Val::I32(width as i32), Val::I32(height as i32), Val::I32(e.out(rgba as *const c_void, (len as usize) * 1, 1) as i32), Val::I64(len as i64)];
        let r = e.call("zgx_guest_zgx_snapshot_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_socket_fn<const K: usize>(data: *mut c_void, user: *mut c_void, kind: u32, at_: *mut c_void, len: usize) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(kind as i32), Val::I32(e.out(at_ as *const c_void, (len as usize) * 1, 1) as i32), Val::I64(len as i64)];
        let r = e.call("zgx_guest_zgx_socket_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_stage_fn<const K: usize>(data: *mut c_void, user: *mut c_void, runtime: *mut c_void) -> *mut c_void {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.hold(runtime) as i32)];
        let r = e.call("zgx_guest_zgx_stage_fn", &args, 1);
        let back = e.handle(r.map_or(0, |v| v.unwrap_i32() as u32));
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_status_fn<const K: usize>(data: *mut c_void, user: *mut c_void, status: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out_with(status as *const c_void, 1, 88, 8, |e, v: &H_zgx_program_status, at| h_zgx_program_status(e, v, at)) as i32)];
        let r = e.call("zgx_guest_zgx_status_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_submit<const K: usize>(data: *mut c_void, user: *mut c_void, text: *mut c_void, len: usize) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out(text as *const c_void, (len as usize) * 1, 1) as i32), Val::I64(len as i64)];
        let r = e.call("zgx_guest_zgx_submit", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_tab_label_fn<const K: usize>(data: *mut c_void, user: *mut c_void, word: u64, out: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(word as i64), Val::I32(e.hold(out) as i32)];
        let r = e.call("zgx_guest_zgx_tab_label_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_term_event_fn<const K: usize>(data: *mut c_void, user: *mut c_void, event: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out_with(event as *const c_void, 1, 64, 8, |e, v: &H_zgx_term_event, at| h_zgx_term_event(e, v, at)) as i32)];
        let r = e.call("zgx_guest_zgx_term_event_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_text_fn<const K: usize>(data: *mut c_void, user: *mut c_void, at_: *mut c_void, len: usize) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out(at_ as *const c_void, (len as usize) * 1, 1) as i32), Val::I64(len as i64)];
        let r = e.call("zgx_guest_zgx_text_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_tick_fn<const K: usize>(data: *mut c_void, user: *mut c_void) -> bool {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32)];
        let r = e.call("zgx_guest_zgx_tick_fn", &args, 1);
        let back = r.map_or(false, |v| v.unwrap_i32() != 0);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_toast_fn<const K: usize>(data: *mut c_void, user: *mut c_void, id: u64, title: *mut c_void, len: usize) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(id as i64), Val::I32(e.out(title as *const c_void, (len as usize) * 1, 1) as i32), Val::I64(len as i64)];
        let r = e.call("zgx_guest_zgx_toast_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_token_shadows_fn<const K: usize>(data: *mut c_void, user: *mut c_void, at_: *mut c_void, len: usize) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out(at_ as *const c_void, (len as usize) * 20, 4) as i32), Val::I64(len as i64)];
        let r = e.call("zgx_guest_zgx_token_shadows_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_track_fn<const K: usize>(data: *mut c_void, user: *mut c_void, name: *mut c_void, len: usize, from: u64, duration: i64) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out(name as *const c_void, (len as usize) * 1, 1) as i32), Val::I64(len as i64), Val::I64(from as i64), Val::I64(duration as i64)];
        let r = e.call("zgx_guest_zgx_track_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_tree_children_fn<const K: usize>(data: *mut c_void, user: *mut c_void, parent: *mut c_void, len: usize, out: *mut c_void, cap: usize) -> i64 {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let n4 = if out.is_null() { 0 } else { cap as usize };
        let g4 = e.room(ptr::null(), n4 * 40, 8);
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out(parent as *const c_void, (len as usize) * 1, 1) as i32), Val::I64(len as i64), Val::I32(g4 as i32), Val::I64(cap as i64)];
        let r = e.call("zgx_guest_zgx_tree_children_fn", &args, 1);
        for k in 0..n4 { *(out as *mut H_zgx_tree_item).add(k) = g_zgx_tree_item(&mut e, g4 + k as u32 * 40); }
        let back = r.map_or(0, |v| v.unwrap_i64() as i64);
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_video_view_fn<const K: usize>(data: *mut c_void, user: *mut c_void, runtime: *mut c_void, clock: *mut c_void) -> *mut c_void {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.hold(runtime) as i32), Val::I32(e.out_with(clock as *const c_void, 1, 32, 8, |e, v: &H_zgx_video_clock, at| h_zgx_video_clock(e, v, at)) as i32)];
        let r = e.call("zgx_guest_zgx_video_view_fn", &args, 1);
        let back = e.handle(r.map_or(0, |v| v.unwrap_i32() as u32));
        e.lend(key);
        back
    }
}

pub(super) unsafe extern "C" fn t_zgx_web_event_fn<const K: usize>(data: *mut c_void, user: *mut c_void, event: *mut c_void) {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I32(e.out_with(event as *const c_void, 1, 64, 8, |e, v: &H_zgx_web_event, at| h_zgx_web_event(e, v, at)) as i32)];
        let r = e.call("zgx_guest_zgx_web_event_fn", &args, 0);
        e.lend(key);
    }
}

pub(super) unsafe extern "C" fn t_zgx_window_build<const K: usize>(data: *mut c_void, user: *mut c_void, window: u64) -> *mut c_void {
    unsafe {
        let (plugin, f, gd, gu, key) = target::<K>(data, user);
        let Some(_entered) = enter(plugin, None) else { return std::mem::zeroed() };
        let mut e = Edge::new(store(plugin));
        let args = [Val::I32(f as i32), Val::I32(gd as i32), Val::I32(gu as i32), Val::I64(window as i64)];
        let r = e.call("zgx_guest_zgx_window_build", &args, 1);
        let back = e.handle(r.map_or(0, |v| v.unwrap_i32() as u32));
        e.lend(key);
        back
    }
}

pub(super) fn link(l: &mut Linker<Guest>) -> wasmtime::Result<()> {
    l.func_wrap("zgx", "zgx_abi", |mut caller: Caller<'_, Guest>, | -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_abi());
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_view_build", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let tree = e.array(p0, 1, 48, |e, at| g_zgx_tree(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_view_build(tree));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_view_free", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let view = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_view_free(view));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_fn_resolver", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 { super::set_resolver_of_the_plugin(caller.data_mut(), p0) as u32 })?;
    l.func_wrap("zgx", "zgx_state_int_new", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let value = p1 as i64;
        let runtime = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_int_new(runtime, value));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_state_int_get", |mut caller: Caller<'_, Guest>, p0: u32| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let state = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_int_get(state));
        e.kept = true;
        r as u64
        }
    })?;
    l.func_wrap("zgx", "zgx_state_int_set", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let value = p1 as i64;
        let state = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_int_set(state, value));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_state_int_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let state = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_int_release(state));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_state_num_new", |mut caller: Caller<'_, Guest>, p0: u32, p1: f64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let value = p1 as f64;
        let runtime = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_num_new(runtime, value));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_state_num_get", |mut caller: Caller<'_, Guest>, p0: u32| -> f64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let state = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_num_get(state));
        e.kept = true;
        r
        }
    })?;
    l.func_wrap("zgx", "zgx_state_num_set", |mut caller: Caller<'_, Guest>, p0: u32, p1: f64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let value = p1 as f64;
        let state = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_num_set(state, value));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_state_num_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let state = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_num_release(state));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_state_f32_new", |mut caller: Caller<'_, Guest>, p0: u32, p1: f32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let value = p1 as f32;
        let runtime = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_f32_new(runtime, value));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_state_f32_get", |mut caller: Caller<'_, Guest>, p0: u32| -> f32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let state = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_f32_get(state));
        e.kept = true;
        r
        }
    })?;
    l.func_wrap("zgx", "zgx_state_f32_set", |mut caller: Caller<'_, Guest>, p0: u32, p1: f32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let value = p1 as f32;
        let state = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_f32_set(state, value));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_state_f32_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let state = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_f32_release(state));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_state_bool_new", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let value = p1 != 0;
        let runtime = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_bool_new(runtime, value));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_state_bool_get", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let state = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_bool_get(state));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_state_bool_set", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let value = p1 != 0;
        let state = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_bool_set(state, value));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_state_bool_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let state = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_bool_release(state));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_state_str_new", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let runtime = e.handle(p0);
        let text = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_str_new(runtime, text, len));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_state_str_get", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let cap = p2 as usize;
        let state = e.handle(p0);
        let out = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_str_get(state, out, cap));
        e.kept = true;
        r as u64
        }
    })?;
    l.func_wrap("zgx", "zgx_state_str_set", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let state = e.handle(p0);
        let text = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_str_set(state, text, len));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_state_str_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let state = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_str_release(state));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_computed_int_new", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let runtime = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_compute_int::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_computed_int_new(runtime, f_, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_computed_num_new", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let runtime = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_compute_num::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_computed_num_new(runtime, f_, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_computed_bool_new", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let runtime = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_compute_bool::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_computed_bool_new(runtime, f_, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_computed_str_new", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let runtime = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_compute_text::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_computed_str_new(runtime, f_, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_computed_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let state = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_computed_release(state));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_debounced_int", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: f64, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let ms = p2 as f64;
        let every = p3 != 0;
        let runtime = e.handle(p0);
        let source = e.handle(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_debounced_int(runtime, source, ms, every));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_debounced_num", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: f64, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let ms = p2 as f64;
        let every = p3 != 0;
        let runtime = e.handle(p0);
        let source = e.handle(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_debounced_num(runtime, source, ms, every));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_debounced_bool", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: f64, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let ms = p2 as f64;
        let every = p3 != 0;
        let runtime = e.handle(p0);
        let source = e.handle(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_debounced_bool(runtime, source, ms, every));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_debounced_str", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: f64, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let ms = p2 as f64;
        let every = p3 != 0;
        let runtime = e.handle(p0);
        let source = e.handle(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_debounced_str(runtime, source, ms, every));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_recipe_new", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let recipe = e.array(p0, 1, 40, |e, at| g_zgx_recipe(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_recipe_new(recipe));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_recipe_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let recipe = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_recipe_release(recipe));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_token", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let name = e.ptr(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_token(name, len));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_theme_declare", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let token = p1 as u32;
        let len = p3 as usize;
        let runtime = e.handle(p0);
        let expr = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_theme_declare(runtime, token, expr, len));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_theme_load", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let runtime = e.handle(p0);
        let path = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_theme_load(runtime, path, len));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_theme_set", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let runtime = e.handle(p0);
        let name = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_theme_set(runtime, name, len));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_app_run", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let window = e.array(p0, 1, 32, |e, at| g_zgx_window(e, at));
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, 0);
        let setup = if p1 == 0 { ptr::null_mut() } else { t_zgx_setup::<0> as *mut c_void };
        let data = calls0;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_app_run(window, setup, data));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_app_runtime", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let app = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_app_runtime(app));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_app_render", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let app = e.handle(p0);
        let view = e.handle(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_app_render(app, view));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_owner_new", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let runtime = e.handle(p0);
        let name = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_owner_new(runtime, name, len));
        e.kept = true;
        r as u64
        }
    })?;
    l.func_wrap("zgx", "zgx_contribute", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u64, p4: u32, p5: u32, p6: u32, p7: u32, p8: u32, p9: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let owner = p1 as u64;
        let len = p3 as usize;
        let place = p4 as u32;
        let priority = p5 as i32;
        let runtime = e.handle(p0);
        let target = e.ptr(p2);
        let calls0 = Calls::make(e.plugin(), [p6, 0, 0, 0, 0, 0, 0, 0], p7, p8, p9);
        let build = if p6 == 0 { ptr::null_mut() } else { t_zgx_build::<0> as *mut c_void };
        let free = free_calls as *mut c_void;
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_contribute(runtime, owner, target, len, place, priority, build, data, user, free));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_filter_text", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u64, p4: u32, p5: u64, p6: u32, p7: u32, p8: u32, p9: u32, p10: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let owner = p1 as u64;
        let len = p3 as usize;
        let prop_len = p5 as usize;
        let priority = p6 as i32;
        let runtime = e.handle(p0);
        let target = e.ptr(p2);
        let prop = e.ptr(p4);
        let calls0 = Calls::make(e.plugin(), [p7, 0, 0, 0, 0, 0, 0, 0], p8, p9, p10);
        let f_ = if p7 == 0 { ptr::null_mut() } else { t_zgx_filter_text_fn::<0> as *mut c_void };
        let free = free_calls as *mut c_void;
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_filter_text(runtime, owner, target, len, prop, prop_len, priority, f_, data, user, free));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_filter_bool", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u64, p4: u32, p5: u64, p6: u32, p7: u32, p8: u32, p9: u32, p10: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let owner = p1 as u64;
        let len = p3 as usize;
        let prop_len = p5 as usize;
        let priority = p6 as i32;
        let runtime = e.handle(p0);
        let target = e.ptr(p2);
        let prop = e.ptr(p4);
        let calls0 = Calls::make(e.plugin(), [p7, 0, 0, 0, 0, 0, 0, 0], p8, p9, p10);
        let f_ = if p7 == 0 { ptr::null_mut() } else { t_zgx_filter_bool_fn::<0> as *mut c_void };
        let free = free_calls as *mut c_void;
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_filter_bool(runtime, owner, target, len, prop, prop_len, priority, f_, data, user, free));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_filter_number", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u64, p4: u32, p5: u64, p6: u32, p7: u32, p8: u32, p9: u32, p10: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let owner = p1 as u64;
        let len = p3 as usize;
        let prop_len = p5 as usize;
        let priority = p6 as i32;
        let runtime = e.handle(p0);
        let target = e.ptr(p2);
        let prop = e.ptr(p4);
        let calls0 = Calls::make(e.plugin(), [p7, 0, 0, 0, 0, 0, 0, 0], p8, p9, p10);
        let f_ = if p7 == 0 { ptr::null_mut() } else { t_zgx_filter_number_fn::<0> as *mut c_void };
        let free = free_calls as *mut c_void;
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_filter_number(runtime, owner, target, len, prop, prop_len, priority, f_, data, user, free));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_filter_handler", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u64, p4: u32, p5: u64, p6: u32, p7: u32, p8: u32, p9: u32, p10: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let owner = p1 as u64;
        let len = p3 as usize;
        let prop_len = p5 as usize;
        let priority = p6 as i32;
        let runtime = e.handle(p0);
        let target = e.ptr(p2);
        let prop = e.ptr(p4);
        let calls0 = Calls::make(e.plugin(), [p7, 0, 0, 0, 0, 0, 0, 0], p8, p9, p10);
        let f_ = if p7 == 0 { ptr::null_mut() } else { t_zgx_filter_handler_fn::<0> as *mut c_void };
        let free = free_calls as *mut c_void;
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_filter_handler(runtime, owner, target, len, prop, prop_len, priority, f_, data, user, free));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_text_out_set", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let out = e.handle(p0);
        let text = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_text_out_set(out, text, len));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_filter_items", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u64, p4: u32, p5: u32, p6: u32, p7: u32, p8: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let owner = p1 as u64;
        let len = p3 as usize;
        let priority = p4 as i32;
        let runtime = e.handle(p0);
        let target = e.ptr(p2);
        let calls0 = Calls::make(e.plugin(), [p5, 0, 0, 0, 0, 0, 0, 0], p6, p7, p8);
        let f_ = if p5 == 0 { ptr::null_mut() } else { t_zgx_filter_items_fn::<0> as *mut c_void };
        let free = free_calls as *mut c_void;
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_filter_items(runtime, owner, target, len, priority, f_, data, user, free));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_items_out_set", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let n_ = p2 as usize;
        let out = e.handle(p0);
        let words = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_items_out_set(out, words, n_));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_retract", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let owner = p1 as u64;
        let runtime = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_retract(runtime, owner));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_post", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let calls0 = Calls::make(e.plugin(), [p0, 0, 0, 0, 0, 0, 0, 0], p1, p2, p3);
        let f_ = if p0 == 0 { ptr::null_mut() } else { t_zgx_callback::<0> as *mut c_void };
        let free = free_calls as *mut c_void;
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_post(f_, data, user, free));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_headless_new", |mut caller: Caller<'_, Guest>, p0: f32, p1: f32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let width = p0 as f32;
        let height = p1 as f32;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_headless_new(width, height));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_headless_runtime", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let headless = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_headless_runtime(headless));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_headless_mount", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let headless = e.handle(p0);
        let view = e.handle(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_headless_mount(headless, view));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_headless_frame", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let headless = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_headless_frame(headless));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_headless_wait", |mut caller: Caller<'_, Guest>, p0: u32, p1: f64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let ms = p1 as f64;
        let headless = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_headless_wait(headless, ms));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_headless_frames", |mut caller: Caller<'_, Guest>, p0: u32, p1: f64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let hz = p1 as f64;
        let headless = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_headless_frames(headless, hz));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_headless_has_text", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let headless = e.handle(p0);
        let text = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_headless_has_text(headless, text, len));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_headless_click_text", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let headless = e.handle(p0);
        let text = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_headless_click_text(headless, text, len));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_headless_click_button", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let button = p3 as u32;
        let headless = e.handle(p0);
        let text = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_headless_click_button(headless, text, len, button));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_headless_hover_text", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let headless = e.handle(p0);
        let text = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_headless_hover_text(headless, text, len));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_headless_wheel_text", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: f32, p4: f32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let dx = p3 as f32;
        let dy = p4 as f32;
        let headless = e.handle(p0);
        let text = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_headless_wheel_text(headless, text, len, dx, dy));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_headless_system", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let prefers = p1 as u32;
        let held = p2 as u32;
        let headless = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_headless_system(headless, prefers, held));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_headless_paste", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let headless = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_headless_paste(headless));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_headless_key", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let held = p3 as u32;
        let headless = e.handle(p0);
        let name = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_headless_key(headless, name, len, held));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_headless_swipe_text", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let forward = p3 != 0;
        let headless = e.handle(p0);
        let text = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_headless_swipe_text(headless, text, len, forward));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_headless_drag_text", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32, p4: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let from_len = p2 as usize;
        let to_len = p4 as usize;
        let headless = e.handle(p0);
        let from = e.ptr(p1);
        let to = e.ptr(p3);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_headless_drag_text(headless, from, from_len, to, to_len));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_headless_drag_out", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: f32, p4: f32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let from_len = p2 as usize;
        let x = p3 as f32;
        let y = p4 as f32;
        let headless = e.handle(p0);
        let from = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_headless_drag_out(headless, from, from_len, x, y));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_headless_bounds", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32, p4: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let up = p3 as u32;
        let headless = e.handle(p0);
        let text = e.ptr(p1);
        let out = e.ptr(p4);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_headless_bounds(headless, text, len, up, out));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_headless_scrollbar", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let headless = e.handle(p0);
        let out = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_headless_scrollbar(headless, out));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_headless_semantics", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32, p4: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let up = p3 as u32;
        let headless = e.handle(p0);
        let text = e.ptr(p1);
        let mut o4: Vec<H_zgx_semantics> = vec![std::mem::zeroed(); if p4 == 0 { 0 } else { 1 }];
        let out = if p4 == 0 { ptr::null_mut() } else { o4.as_mut_ptr() as *mut c_void };
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_headless_semantics(headless, text, len, up, out));
        e.kept = true;
        for (k, v) in o4.iter().enumerate() { h_zgx_semantics(&mut e, v, p4 + k as u32 * 104); }
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_headless_semantics_ref", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let headless = e.handle(p0);
        let r_ = e.handle(p1);
        let mut o2: Vec<H_zgx_semantics> = vec![std::mem::zeroed(); if p2 == 0 { 0 } else { 1 }];
        let out = if p2 == 0 { ptr::null_mut() } else { o2.as_mut_ptr() as *mut c_void };
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_headless_semantics_ref(headless, r_, out));
        e.kept = true;
        for (k, v) in o2.iter().enumerate() { h_zgx_semantics(&mut e, v, p2 + k as u32 * 104); }
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_headless_type", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let headless = e.handle(p0);
        let text = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_headless_type(headless, text, len));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_headless_free", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let headless = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_headless_free(headless));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_anim", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let raw = e.array(p0, 1, 112, |e, at| g_zgx_raw_anim(e, at));
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let why = if p1 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_anim(raw, why, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_eased", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32, p5: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let tag = p0 as u8;
        let state = e.handle(p1);
        let spec = e.handle(p2);
        let calls0 = Calls::shared(e.plugin(), [p3, 0, 0, 0, 0, 0, 0, 0], p4, p5);
        let why = if p3 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_eased(tag, state, spec, why, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_spring_to", |mut caller: Caller<'_, Guest>, p0: u32, p1: f64, p2: u32, p3: u32, p4: u32, p5: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let target = p1 as f64;
        let state = e.handle(p0);
        let params = e.ptr(p2);
        let calls0 = Calls::shared(e.plugin(), [p3, 0, 0, 0, 0, 0, 0, 0], p4, p5);
        let done = if p3 == 0 { ptr::null_mut() } else { t_zgx_callback::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_spring_to(state, target, params, done, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_spring_stop", |mut caller: Caller<'_, Guest>, p0: u32| -> f64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let run = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_spring_stop(run));
        e.kept = true;
        r
        }
    })?;
    l.func_wrap("zgx", "zgx_anime_table_new", |mut caller: Caller<'_, Guest>, | -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_anime_table_new());
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_anime_table_free", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let table = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_anime_table_free(table));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_anime_put", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let key_len = p2 as usize;
        let table = e.handle(p0);
        let key_ = e.ptr(p1);
        let value = e.array(p3, 1, 48, |e, at| g_zgx_anime_value(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_anime_put(table, key_, key_len, value));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_anime_ready", |mut caller: Caller<'_, Guest>, | -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_anime_ready());
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_animate", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32, p4: u32, p5: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let targets = e.ptr(p0);
        let params = e.handle(p2);
        let calls0 = Calls::shared(e.plugin(), [p3, 0, 0, 0, 0, 0, 0, 0], p4, p5);
        let why = if p3 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_animate(targets, len, params, why, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_anime_set", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32, p4: u32, p5: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let targets = e.ptr(p0);
        let props = e.handle(p2);
        let calls0 = Calls::shared(e.plugin(), [p3, 0, 0, 0, 0, 0, 0, 0], p4, p5);
        let why = if p3 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_anime_set(targets, len, props, why, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_animate_states", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32, p4: u32, p5: u32, p6: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let count = p1 as usize;
        let fields = p2 != 0;
        let states = e.array(p0, count as usize, 24, |e, at| g_zgx_anime_state(e, at));
        let params = e.handle(p3);
        let calls0 = Calls::shared(e.plugin(), [p4, 0, 0, 0, 0, 0, 0, 0], p5, p6);
        let why = if p4 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_animate_states(states, count, fields, params, why, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_anime_set_states", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32, p4: u32, p5: u32, p6: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let count = p1 as usize;
        let fields = p2 != 0;
        let states = e.array(p0, count as usize, 24, |e, at| g_zgx_anime_state(e, at));
        let props = e.handle(p3);
        let calls0 = Calls::shared(e.plugin(), [p4, 0, 0, 0, 0, 0, 0, 0], p5, p6);
        let why = if p4 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_anime_set_states(states, count, fields, props, why, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_animation_do", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: f64| -> f64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let op = p1 as u32;
        let arg = p2 as f64;
        let animation = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_animation_do(animation, op, arg));
        e.kept = true;
        r
        }
    })?;
    l.func_wrap("zgx", "zgx_animation_then", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let animation = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_anime_clip_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_animation_then(animation, f_, data, user));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_animation_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let animation = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_animation_release(animation));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_anime_animatable", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32, p4: u32, p5: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let targets = e.ptr(p0);
        let params = e.handle(p2);
        let calls0 = Calls::shared(e.plugin(), [p3, 0, 0, 0, 0, 0, 0, 0], p4, p5);
        let why = if p3 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_anime_animatable(targets, len, params, why, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_animatable_to", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32, p4: f64, p5: u32, p6: u64, p7: u32, p8: u32, p9: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let duration = p4 as f64;
        let ease_len = p6 as usize;
        let animatable = e.handle(p0);
        let name = e.ptr(p1);
        let value = e.array(p3, 1, 48, |e, at| g_zgx_anime_value(e, at));
        let ease = e.ptr(p5);
        let calls0 = Calls::shared(e.plugin(), [p7, 0, 0, 0, 0, 0, 0, 0], p8, p9);
        let why = if p7 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_animatable_to(animatable, name, len, value, duration, ease, ease_len, why, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_animatable_get", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32, p4: u32, p5: u32, p6: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let animatable = e.handle(p0);
        let name = e.ptr(p1);
        let num = e.ptr(p3);
        let calls0 = Calls::shared(e.plugin(), [p4, 0, 0, 0, 0, 0, 0, 0], p5, p6);
        let text = if p4 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_animatable_get(animatable, name, len, num, text, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_animatable_stop", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let revert = p1 != 0;
        let animatable = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_animatable_stop(animatable, revert));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_animatable_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let animatable = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_animatable_release(animatable));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_anime_scope", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let defaults = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_anime_scope(defaults));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_scope_add", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let scope = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_scope_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scope_add(scope, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_scope_revert", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let scope = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scope_revert(scope));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_scope_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let scope = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scope_release(scope));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_anime_spring", |mut caller: Caller<'_, Guest>, p0: f64, p1: f64, p2: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let bounce = p0 as f64;
        let duration = p1 as f64;
        let out = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_anime_spring(bounce, duration, out));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_anime_timeline", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let params = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let why = if p1 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_anime_timeline(params, why, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_anime_timer", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let params = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let why = if p1 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_anime_timer(params, why, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_timeline_add", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32, p4: u32, p5: u32, p6: u32, p7: u32, p8: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let set = p5 != 0;
        let timeline = e.handle(p0);
        let targets = e.ptr(p1);
        let params = e.handle(p3);
        let at_ = e.array(p4, 1, 48, |e, at| g_zgx_anime_value(e, at));
        let calls0 = Calls::shared(e.plugin(), [p6, 0, 0, 0, 0, 0, 0, 0], p7, p8);
        let why = if p6 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_timeline_add(timeline, targets, len, params, at_, set, why, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_timeline_add_states", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32, p4: u32, p5: u32, p6: u32, p7: u32, p8: u32, p9: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let count = p2 as usize;
        let fields = p3 != 0;
        let set = p6 != 0;
        let timeline = e.handle(p0);
        let states = e.array(p1, count as usize, 24, |e, at| g_zgx_anime_state(e, at));
        let params = e.handle(p4);
        let at_ = e.array(p5, 1, 48, |e, at| g_zgx_anime_value(e, at));
        let calls0 = Calls::shared(e.plugin(), [p7, 0, 0, 0, 0, 0, 0, 0], p8, p9);
        let why = if p7 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_timeline_add_states(timeline, states, count, fields, params, at_, set, why, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_timeline_call", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let timeline = e.handle(p0);
        let at_ = e.array(p4, 1, 48, |e, at| g_zgx_anime_value(e, at));
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_anime_clip_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_timeline_call(timeline, f_, data, user, at_));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_timeline_label", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let timeline = e.handle(p0);
        let name = e.ptr(p1);
        let at_ = e.array(p3, 1, 48, |e, at| g_zgx_anime_value(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_timeline_label(timeline, name, len, at_));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_timeline_sync", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let timeline = e.handle(p0);
        let animation = e.handle(p1);
        let at_ = e.array(p2, 1, 48, |e, at| g_zgx_anime_value(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_timeline_sync(timeline, animation, at_));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_timeline_remove", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let timeline = e.handle(p0);
        let targets = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_timeline_remove(timeline, targets, len));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_animation_label", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| -> f64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let animation = e.handle(p0);
        let name = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_animation_label(animation, name, len));
        e.kept = true;
        r
        }
    })?;
    l.func_wrap("zgx", "zgx_anime_engine", |mut caller: Caller<'_, Guest>, p0: u32, p1: f64| -> f64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let op = p0 as u32;
        let arg = p1 as f64;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_anime_engine(op, arg));
        e.kept = true;
        r
        }
    })?;
    l.func_wrap("zgx", "zgx_anime_get", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u64, p4: u32, p5: u32, p6: u32, p7: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let prop_len = p3 as usize;
        let targets = e.ptr(p0);
        let property = e.ptr(p2);
        let num = e.ptr(p4);
        let calls0 = Calls::shared(e.plugin(), [p5, 0, 0, 0, 0, 0, 0, 0], p6, p7);
        let text = if p5 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_anime_get(targets, len, property, prop_len, num, text, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_anime_remove", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let targets = e.ptr(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_anime_remove(targets, len));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_anime_clean", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32, p4: u32, p5: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let count = p5 as usize;
        let targets = e.ptr(p0);
        let animation = e.handle(p2);
        let props = e.array(p3, count as usize, 4, |e, at| e.ptr(e.rd::<u32>(at)));
        let lens = e.array(p4, count as usize, 8, |e, at| e.rd::<u64>(at) as usize);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_anime_clean(targets, len, animation, props, lens, count));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_anime_draggable", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32, p4: u32, p5: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let target = e.ptr(p0);
        let params = e.handle(p2);
        let calls0 = Calls::shared(e.plugin(), [p3, 0, 0, 0, 0, 0, 0, 0], p4, p5);
        let why = if p3 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_anime_draggable(target, len, params, why, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_draggable_do", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: f64| -> f64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let op = p1 as u32;
        let arg = p2 as f64;
        let draggable = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_draggable_do(draggable, op, arg));
        e.kept = true;
        r
        }
    })?;
    l.func_wrap("zgx", "zgx_draggable_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let draggable = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_draggable_release(draggable));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_motion_path_new", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32, p4: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let d = e.ptr(p0);
        let calls0 = Calls::shared(e.plugin(), [p2, 0, 0, 0, 0, 0, 0, 0], p3, p4);
        let why = if p2 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_motion_path_new(d, len, why, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_motion_path_length", |mut caller: Caller<'_, Guest>, p0: u32| -> f64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let path = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_motion_path_length(path));
        e.kept = true;
        r
        }
    })?;
    l.func_wrap("zgx", "zgx_motion_path_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let path = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_motion_path_release(path));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_days_in_month", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let year = p0 as i32;
        let month = p1 as u8;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_days_in_month(year, month));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_is_leap_year", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let year = p0 as i32;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_is_leap_year(year));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_local_seconds", |mut caller: Caller<'_, Guest>, | -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_local_seconds());
        e.kept = true;
        r as u64
        }
    })?;
    l.func_wrap("zgx", "zgx_utc_offset", |mut caller: Caller<'_, Guest>, | -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_utc_offset());
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_fuzzy_score", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u64, p4: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let query_len = p1 as usize;
        let candidate_len = p3 as usize;
        let query = e.ptr(p0);
        let candidate = e.ptr(p2);
        let score = e.ptr(p4);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_fuzzy_score(query, query_len, candidate, candidate_len, score));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_editor_step", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let which = p1 as u32;
        let ref_ = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_editor_step(ref_, which));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_editor_scroll_to_line", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let line = p1 as u64;
        let align = p2 as u32;
        let ref_ = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_editor_scroll_to_line(ref_, line, align));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_editor_offset_at", |mut caller: Caller<'_, Guest>, p0: u32, p1: f32, p2: f32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let x = p1 as f32;
        let y = p2 as f32;
        let ref_ = e.handle(p0);
        let out = e.ptr(p3);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_editor_offset_at(ref_, x, y, out));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_editor_insert_atom", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32, p4: u32, p5: u32, p6: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let label_len = p2 as usize;
        let ref_ = e.handle(p0);
        let label = e.ptr(p1);
        let atom = e.array(p3, 1, 80, |e, at| g_zgx_atom(e, at));
        let calls0 = Calls::shared(e.plugin(), [p4, 0, 0, 0, 0, 0, 0, 0], p5, p6);
        let key_ = if p4 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_editor_insert_atom(ref_, label, label_len, atom, key_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_editor_atoms", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let ref_ = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_atoms_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_editor_atoms(ref_, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_area_containers", |mut caller: Caller<'_, Guest>, | {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_area_containers());
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_scrollbar_style_new", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let style = e.array(p0, 1, 72, |e, at| g_zgx_scrollbar_style(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scrollbar_style_new(style));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_scrollbar_style_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let style = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scrollbar_style_release(style));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_theme_new", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u64, p4: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let count = p3 as usize;
        let fixed_text_size = p4 != 0;
        let name = e.ptr(p0);
        let tokens = e.array(p2, count as usize, 16, |e, at| g_zgx_theme_token(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_theme_new(name, len, tokens, count, fixed_text_size));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_theme_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let theme = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_theme_release(theme));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_focus_hold_new", |mut caller: Caller<'_, Guest>, | -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_focus_hold_new());
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_focus_hold_take", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let hold = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_focus_hold_take(hold));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_focus_hold_forget", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let hold = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_focus_hold_forget(hold));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_focus_hold_free", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let hold = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_focus_hold_free(hold));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_combo_item", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let has_detail = p4 != 0;
        let out = e.handle(p0);
        let value = g_zgx_str(&mut e, p1);
        let label = g_zgx_str(&mut e, p2);
        let detail = g_zgx_str(&mut e, p3);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_combo_item(out, value, label, detail, has_detail));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_tab_label", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let closable = p2 != 0;
        let out = e.handle(p0);
        let label = g_zgx_str(&mut e, p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_tab_label(out, label, closable));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_select_option", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let disabled = p3 != 0;
        let out = e.handle(p0);
        let value = g_zgx_str(&mut e, p1);
        let label = g_zgx_str(&mut e, p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_select_option(out, value, label, disabled));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_area_controls", |mut caller: Caller<'_, Guest>, | {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_area_controls());
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_area_editing", |mut caller: Caller<'_, Guest>, | {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_area_editing());
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_state_text_new", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let runtime = e.handle(p0);
        let text = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_text_new(runtime, text, len));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_state_text_get", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let cap = p2 as usize;
        let state = e.handle(p0);
        let out = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_text_get(state, out, cap));
        e.kept = true;
        r as u64
        }
    })?;
    l.func_wrap("zgx", "zgx_state_text_set", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let state = e.handle(p0);
        let text = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_text_set(state, text, len));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_state_text_append", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let state = e.handle(p0);
        let text = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_text_append(state, text, len));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_state_text_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let state = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_text_release(state));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_term_new", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let runtime = e.handle(p0);
        let options = e.array(p1, 1, 56, |e, at| g_zgx_term_options(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_term_new(runtime, options));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_term_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let term = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_term_release(term));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_term_terminal", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let term = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_term_terminal(term));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_term_id", |mut caller: Caller<'_, Guest>, p0: u32| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let term = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_term_id(term));
        e.kept = true;
        r as u64
        }
    })?;
    l.func_wrap("zgx", "zgx_term_on_event", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let term = e.handle(p0);
        let calls0 = Calls::make(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3, p4);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_term_event_fn::<0> as *mut c_void };
        let free = free_calls as *mut c_void;
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_term_on_event(term, f_, data, user, free));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_term_tell", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let term = e.handle(p0);
        let event = e.array(p1, 1, 64, |e, at| g_zgx_term_event(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_term_tell(term, event));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_term_on_clipboard_read", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let term = e.handle(p0);
        let calls0 = Calls::make(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3, p4);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_clipboard_read_fn::<0> as *mut c_void };
        let free = free_calls as *mut c_void;
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_term_on_clipboard_read(term, f_, data, user, free));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_term_clipboard_answer", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let allow = p1 != 0;
        let request = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_term_clipboard_answer(request, allow));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_term_text", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let which = p1 as u32;
        let term = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p2, 0, 0, 0, 0, 0, 0, 0], p3, p4);
        let f_ = if p2 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_term_text(term, which, f_, data, user));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_term_num", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> f64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let which = p1 as u32;
        let term = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_term_num(term, which));
        e.kept = true;
        r
        }
    })?;
    l.func_wrap("zgx", "zgx_term_status", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let term = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_status_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_term_status(term, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_term_pointer", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let term = e.handle(p0);
        let out = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_term_pointer(term, out));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_term_do", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let what = p1 as u32;
        let term = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_term_do(term, what));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_term_send", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let how = p1 as u32;
        let len = p3 as usize;
        let term = e.handle(p0);
        let text = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_term_send(term, how, text, len));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_term_needs_confirm", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let term = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_term_needs_confirm(term));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_term_snapshot", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let max_width = p1 as u32;
        let term = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p2, 0, 0, 0, 0, 0, 0, 0], p3, p4);
        let f_ = if p2 == 0 { ptr::null_mut() } else { t_zgx_pixels_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_term_snapshot(term, max_width, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_term_resolve_processes", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let calls0 = Calls::make(e.plugin(), [p0, 0, 0, 0, 0, 0, 0, 0], p1, p2, p3);
        let f_ = if p0 == 0 { ptr::null_mut() } else { t_zgx_resolve_fn::<0> as *mut c_void };
        let free = free_calls as *mut c_void;
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_term_resolve_processes(f_, data, user, free));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_term_processes_pushed", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let pushed = p0 != 0;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_term_processes_pushed(pushed));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_term_processes_changed", |mut caller: Caller<'_, Guest>, | {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_term_processes_changed());
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_web_new", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let runtime = e.handle(p0);
        let options = e.array(p1, 1, 72, |e, at| g_zgx_web_options(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_web_new(runtime, options));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_web_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let web = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_web_release(web));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_web_view", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let web = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_web_view(web));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_web_id", |mut caller: Caller<'_, Guest>, p0: u32| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let web = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_web_id(web));
        e.kept = true;
        r as u64
        }
    })?;
    l.func_wrap("zgx", "zgx_web_on_event", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let web = e.handle(p0);
        let calls0 = Calls::make(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3, p4);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_web_event_fn::<0> as *mut c_void };
        let free = free_calls as *mut c_void;
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_web_on_event(web, f_, data, user, free));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_web_tell", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let web = e.handle(p0);
        let event = e.array(p1, 1, 64, |e, at| g_zgx_web_event(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_web_tell(web, event));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_web_text", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let which = p1 as u32;
        let web = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p2, 0, 0, 0, 0, 0, 0, 0], p3, p4);
        let f_ = if p2 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_web_text(web, which, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_web_num", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> f64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let which = p1 as u32;
        let web = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_web_num(web, which));
        e.kept = true;
        r
        }
    })?;
    l.func_wrap("zgx", "zgx_web_pointer", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let web = e.handle(p0);
        let out = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_web_pointer(web, out));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_web_favicon", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let web = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_pixels_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_web_favicon(web, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_web_do", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let what = p1 as u32;
        let web = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_web_do(web, what));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_web_send", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let how = p1 as u32;
        let web = e.handle(p0);
        let text = g_zgx_str(&mut e, p2);
        let base = g_zgx_str(&mut e, p3);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_web_send(web, how, text, base));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_web_zoom", |mut caller: Caller<'_, Guest>, p0: u32, p1: f64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let zoom = p1 as f64;
        let web = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_web_zoom(web, zoom));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_web_eval", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32, p5: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let web = e.handle(p0);
        let js = g_zgx_str(&mut e, p1);
        let calls0 = Calls::make(e.plugin(), [p2, 0, 0, 0, 0, 0, 0, 0], p3, p4, p5);
        let f_ = if p2 == 0 { ptr::null_mut() } else { t_zgx_reply_fn::<0> as *mut c_void };
        let free = free_calls as *mut c_void;
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_web_eval(web, js, f_, data, user, free));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_web_clear_site_data", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32, p5: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let web = e.handle(p0);
        let url = g_zgx_str(&mut e, p1);
        let calls0 = Calls::make(e.plugin(), [p2, 0, 0, 0, 0, 0, 0, 0], p3, p4, p5);
        let f_ = if p2 == 0 { ptr::null_mut() } else { t_zgx_reply_fn::<0> as *mut c_void };
        let free = free_calls as *mut c_void;
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_web_clear_site_data(web, url, f_, data, user, free));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_web_snapshot", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32, p5: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let full_page = p1 != 0;
        let web = e.handle(p0);
        let calls0 = Calls::make(e.plugin(), [p2, 0, 0, 0, 0, 0, 0, 0], p3, p4, p5);
        let f_ = if p2 == 0 { ptr::null_mut() } else { t_zgx_snapshot_fn::<0> as *mut c_void };
        let free = free_calls as *mut c_void;
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_web_snapshot(web, full_page, f_, data, user, free));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_web_on_download", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let web = e.handle(p0);
        let calls0 = Calls::make(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3, p4);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_download_fn::<0> as *mut c_void };
        let free = free_calls as *mut c_void;
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_web_on_download(web, f_, data, user, free));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_web_download_save", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32, p5: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let request = e.handle(p0);
        let path = g_zgx_str(&mut e, p1);
        let calls0 = Calls::make(e.plugin(), [p2, 0, 0, 0, 0, 0, 0, 0], p3, p4, p5);
        let f_ = if p2 == 0 { ptr::null_mut() } else { t_zgx_download_status_fn::<0> as *mut c_void };
        let free = free_calls as *mut c_void;
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_web_download_save(request, path, f_, data, user, free));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_web_download_cancel", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let request = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_web_download_cancel(request));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_scheme_respond", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let status = p1 as u16;
        let len = p4 as usize;
        let responder = e.handle(p0);
        let headers = g_zgx_str(&mut e, p2);
        let body = e.ptr(p3);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scheme_respond(responder, status, headers, body, len));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_scheme_fail", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let responder = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scheme_fail(responder));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_web_go_to_history", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let n_ = p1 as i32;
        let web = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_web_go_to_history(web, n_));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_web_history", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let forward = p1 != 0;
        let web = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p2, 0, 0, 0, 0, 0, 0, 0], p3, p4);
        let f_ = if p2 == 0 { ptr::null_mut() } else { t_zgx_history_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_web_history(web, forward, f_, data, user));
        e.kept = true;
        r as u64
        }
    })?;
    l.func_wrap("zgx", "zgx_web_find", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32, p5: u32, p6: u32, p7: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let backwards = p2 != 0;
        let case_sensitive = p3 != 0;
        let web = e.handle(p0);
        let text = g_zgx_str(&mut e, p1);
        let calls0 = Calls::make(e.plugin(), [p4, 0, 0, 0, 0, 0, 0, 0], p5, p6, p7);
        let f_ = if p4 == 0 { ptr::null_mut() } else { t_zgx_reply_fn::<0> as *mut c_void };
        let free = free_calls as *mut c_void;
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_web_find(web, text, backwards, case_sensitive, f_, data, user, free));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_web_navigation_policy", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let web = e.handle(p0);
        let calls0 = Calls::make(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3, p4);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_navigation_fn::<0> as *mut c_void };
        let free = free_calls as *mut c_void;
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_web_navigation_policy(web, f_, data, user, free));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_session_spawn", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32, p5: u32, p6: u32, p7: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let options = e.array(p0, 1, 56, |e, at| g_zgx_session_options(e, at));
        let size = e.ptr(p1);
        let calls0 = Calls::make(e.plugin(), [p2, 0, 0, 0, 0, 0, 0, 0], p3, p4, p5);
        let wake = if p2 == 0 { ptr::null_mut() } else { t_zgx_free::<0> as *mut c_void };
        let free = free_calls as *mut c_void;
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        let calls1 = Calls::shared(e.plugin(), [p6, 0, 0, 0, 0, 0, 0, 0], p7, 0);
        let error = if p6 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let error_data = calls1;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_session_spawn(options, size, wake, data, user, free, error, error_data));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_session_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let session = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_session_release(session));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_session_write", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let session = e.handle(p0);
        let bytes = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_session_write(session, bytes, len));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_session_resize", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let session = e.handle(p0);
        let size = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_session_resize(session, size));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_session_size", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let session = e.handle(p0);
        let out = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_session_size(session, out));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_session_set_palette", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let session = e.handle(p0);
        let palette = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_session_set_palette(session, palette));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_session_events", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let session = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_session_event_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_session_events(session, f_, data, user));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_session_answer_clipboard", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let allow = p2 != 0;
        let session = e.handle(p0);
        let request = e.handle(p1);
        let text = g_zgx_str(&mut e, p3);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_session_answer_clipboard(session, request, allow, text));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_session_num", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> f64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let which = p1 as u32;
        let session = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_session_num(session, which));
        e.kept = true;
        r
        }
    })?;
    l.func_wrap("zgx", "zgx_session_screen", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let session = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_session_screen(session, f_, data, user));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_process_name", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let pid = p0 as u32;
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_process_name(pid, f_, data, user));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_audio_offline", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let runtime = e.handle(p0);
        let config = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_audio_offline(runtime, config));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_audio_render", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let out = e.ptr(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_audio_render(out, len));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_audio_pulled", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32, p5: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let runtime = e.handle(p0);
        let config = e.ptr(p1);
        let calls0 = Calls::make(e.plugin(), [p2, 0, 0, 0, 0, 0, 0, 0], p3, p4, p5);
        let wake = if p2 == 0 { ptr::null_mut() } else { t_zgx_free::<0> as *mut c_void };
        let free = free_calls as *mut c_void;
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_audio_pulled(runtime, config, wake, data, user, free));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_audio_pull_fill", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let pull = e.handle(p0);
        let out = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_audio_pull_fill(pull, out, len));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_audio_pull_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let pull = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_audio_pull_release(pull));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_audio_pull_running", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let pull = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_audio_pull_running(pull));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_audio_pull_set_rate", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let rate = p1 as u32;
        let pull = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_audio_pull_set_rate(pull, rate));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_audio_end", |mut caller: Caller<'_, Guest>, | {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_audio_end());
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_audio_update", |mut caller: Caller<'_, Guest>, | {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_audio_update());
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_audio_now", |mut caller: Caller<'_, Guest>, | -> f64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_audio_now());
        e.kept = true;
        r
        }
    })?;
    l.func_wrap("zgx", "zgx_audio_prewarm", |mut caller: Caller<'_, Guest>, | {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_audio_prewarm());
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_audio_ui_sounds_enabled", |mut caller: Caller<'_, Guest>, | -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_audio_ui_sounds_enabled());
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_audio_set_ui_sounds", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let enabled = p0 != 0;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_audio_set_ui_sounds(enabled));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_audio_rate", |mut caller: Caller<'_, Guest>, | -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_audio_rate());
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_audio_block_times", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let room = p1 as usize;
        let out = e.ptr(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_audio_block_times(out, room));
        e.kept = true;
        r as u64
        }
    })?;
    l.func_wrap("zgx", "zgx_audio_stats", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let out = e.ptr(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_audio_stats(out));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_audio_device_error", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let calls0 = Calls::shared(e.plugin(), [p0, 0, 0, 0, 0, 0, 0, 0], p1, p2);
        let f_ = if p0 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_audio_device_error(f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_sound_load", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let preload = p3 != 0;
        let runtime = e.handle(p0);
        let path = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_sound_load(runtime, path, len, preload));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_sound_load_bytes", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let runtime = e.handle(p0);
        let at_ = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_sound_load_bytes(runtime, at_, len));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_sound_from_samples", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32, p4: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let channels = p3 as u32;
        let rate = p4 as u32;
        let runtime = e.handle(p0);
        let samples = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_sound_from_samples(runtime, samples, len, channels, rate));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_sound_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let sound = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_sound_release(sound));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_sound_ready", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let sound = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_sound_ready(sound));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_sound_duration", |mut caller: Caller<'_, Guest>, p0: u32| -> f64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let sound = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_sound_duration(sound));
        e.kept = true;
        r
        }
    })?;
    l.func_wrap("zgx", "zgx_sound_format", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let sound = e.handle(p0);
        let out = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_sound_format(sound, out));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_sound_error", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let sound = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_sound_error(sound, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_sound_level", |mut caller: Caller<'_, Guest>, p0: f32, p1: f32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let gain = p0 as f32;
        let pitch = p1 as f32;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_sound_level(gain, pitch));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_sound_activate", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let sound = e.handle(p0);
        let level = e.handle(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_sound_activate(sound, level));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_audio_play", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let sound = e.handle(p0);
        let play = e.array(p1, 1, 104, |e, at| g_zgx_play(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_audio_play(sound, play));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_audio_music", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let path = e.ptr(p0);
        let play = e.array(p2, 1, 104, |e, at| g_zgx_play(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_audio_music(path, len, play));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_voice_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let voice = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_voice_release(voice));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_voice_playing", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let voice = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_voice_playing(voice));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_voice_id", |mut caller: Caller<'_, Guest>, p0: u32| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let voice = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_voice_id(voice));
        e.kept = true;
        r as u64
        }
    })?;
    l.func_wrap("zgx", "zgx_voice_at", |mut caller: Caller<'_, Guest>, p0: u32, p1: f64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let seconds = p1 as f64;
        let voice = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_voice_at(voice, seconds));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_voice_stop", |mut caller: Caller<'_, Guest>, p0: u32, p1: f64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let seconds = p1 as f64;
        let voice = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_voice_stop(voice, seconds));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_voice_fade", |mut caller: Caller<'_, Guest>, p0: u32, p1: f32, p2: f64, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let gain = p1 as f32;
        let seconds = p2 as f64;
        let curve = p3 as u32;
        let voice = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_voice_fade(voice, gain, seconds, curve));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_voice_set", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: f32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let which = p1 as u32;
        let value = p2 as f32;
        let voice = e.handle(p0);
        let state = e.handle(p3);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_voice_set(voice, which, value, state));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_voice_send", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: f32, p3: f64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let level = p2 as f32;
        let seconds = p3 as f64;
        let voice = e.handle(p0);
        let bus = e.handle(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_voice_send(voice, bus, level, seconds));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_voice_crossfade", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: f64, p3: f32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let seconds = p2 as f64;
        let gain = p3 as f32;
        let voice = e.handle(p0);
        let to = e.handle(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_voice_crossfade(voice, to, seconds, gain));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_audio_bus", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let name = e.ptr(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_audio_bus(name, len));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_audio_add_bus", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let name_len = p1 as usize;
        let parent_len = p3 as usize;
        let name = e.ptr(p0);
        let parent = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_audio_add_bus(name, name_len, parent, parent_len));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_bus_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let bus = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_bus_release(bus));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_bus_name", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let bus = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_bus_name(bus, f_, data, user));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_bus_at", |mut caller: Caller<'_, Guest>, p0: u32, p1: f64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let seconds = p1 as f64;
        let bus = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_bus_at(bus, seconds));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_bus_set", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: f32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let which = p1 as u32;
        let value = p2 as f32;
        let bus = e.handle(p0);
        let state = e.handle(p3);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_bus_set(bus, which, value, state));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_bus_fade", |mut caller: Caller<'_, Guest>, p0: u32, p1: f32, p2: f64, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let gain = p1 as f32;
        let seconds = p2 as f64;
        let curve = p3 as u32;
        let bus = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_bus_fade(bus, gain, seconds, curve));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_bus_level", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let bus = e.handle(p0);
        let out = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_bus_level(bus, out));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_bus_add_effect", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let bus = e.handle(p0);
        let effect = e.array(p1, 1, 76, |e, at| g_zgx_effect(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_bus_add_effect(bus, effect));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_bus_duck", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let bus = e.handle(p0);
        let side = e.handle(p1);
        let values = e.ptr(p2);
        let states = e.array(p3, 4, 4, |e, at| e.handle(e.rd::<u32>(at)));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_bus_duck(bus, side, values, states));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_bus_add_custom_effect", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let bus = e.handle(p0);
        let effect = e.array(p1, 1, 48, |e, at| g_zgx_custom_effect(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_bus_add_custom_effect(bus, effect));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_audio_effect_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let effect = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_audio_effect_release(effect));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_audio_effect_at", |mut caller: Caller<'_, Guest>, p0: u32, p1: f64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let seconds = p1 as f64;
        let effect = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_audio_effect_at(effect, seconds));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_audio_effect_set", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: f32, p4: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let value = p3 as f32;
        let effect = e.handle(p0);
        let name = e.ptr(p1);
        let state = e.handle(p4);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_audio_effect_set(effect, name, len, value, state));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_audio_effect_fade", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: f32, p4: f64, p5: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let value = p3 as f32;
        let seconds = p4 as f64;
        let curve = p5 as u32;
        let effect = e.handle(p0);
        let name = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_audio_effect_fade(effect, name, len, value, seconds, curve));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_audio_effect_remove", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let effect = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_audio_effect_remove(effect));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_effect_context_value", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64| -> f32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let index = p1 as usize;
        let context = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_effect_context_value(context, index));
        e.kept = true;
        r
        }
    })?;
    l.func_wrap("zgx", "zgx_effect_context_value_at", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u64| -> f32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let index = p1 as usize;
        let frame = p2 as usize;
        let context = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_effect_context_value_at(context, index, frame));
        e.kept = true;
        r
        }
    })?;
    l.func_wrap("zgx", "zgx_effect_context_block", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let context = e.handle(p0);
        let out = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_effect_context_block(context, out));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_effect_context_side_chain", |mut caller: Caller<'_, Guest>, p0: u32| -> f32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let context = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_effect_context_side_chain(context));
        e.kept = true;
        r
        }
    })?;
    l.func_wrap("zgx", "zgx_hrtf_set_new", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32, p4: u32, p5: u64, p6: u32, p7: u32, p8: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let rate = p0 as u32;
        let count = p2 as usize;
        let taps = p5 as usize;
        let directions = e.ptr(p1);
        let left = e.ptr(p3);
        let right = e.ptr(p4);
        let calls0 = Calls::shared(e.plugin(), [p6, 0, 0, 0, 0, 0, 0, 0], p7, p8);
        let error = if p6 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_hrtf_set_new(rate, directions, count, left, right, taps, error, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_hrtf_set_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let set = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_hrtf_set_release(set));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_bus_add_binaural", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let bus = e.handle(p0);
        let set = e.handle(p1);
        let values = e.ptr(p2);
        let states = e.array(p3, 2, 4, |e, at| e.handle(e.rd::<u32>(at)));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_bus_add_binaural(bus, set, values, states));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_wav_write", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u64, p4: u32, p5: u32, p6: u32, p7: u32, p8: u32, p9: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let path_len = p1 as usize;
        let len = p3 as usize;
        let channels = p4 as u32;
        let rate = p5 as u32;
        let encoding = p6 as u32;
        let path = e.ptr(p0);
        let samples = e.ptr(p2);
        let calls0 = Calls::shared(e.plugin(), [p7, 0, 0, 0, 0, 0, 0, 0], p8, p9);
        let error = if p7 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_wav_write(path, path_len, samples, len, channels, rate, encoding, error, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_wav_read", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32, p4: u32, p5: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let at_ = e.ptr(p0);
        let calls0 = Calls::shared(e.plugin(), [p2, p3, 0, 0, 0, 0, 0, 0], p4, p5);
        let f_ = if p2 == 0 { ptr::null_mut() } else { t_zgx_samples_fn::<0> as *mut c_void };
        let error = if p3 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<1> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_wav_read(at_, len, f_, error, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_spatial_place", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let e_ = e.array(p0, 1, 64, |e, at| g_zgx_emitter(e, at));
        let position = e.ptr(p1);
        let velocity = e.ptr(p2);
        let l_ = e.ptr(p3);
        let out = e.ptr(p4);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_spatial_place(e_, position, velocity, l_, out));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_spatial_update", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32, p5: u32, p6: f64, p7: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let until_next = p6 as f64;
        let voice = e.handle(p0);
        let air = e.handle(p1);
        let e_ = e.array(p2, 1, 64, |e, at| g_zgx_emitter(e, at));
        let position = e.ptr(p3);
        let velocity = e.ptr(p4);
        let l_ = e.ptr(p5);
        let out = e.ptr(p7);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_spatial_update(voice, air, e_, position, velocity, l_, until_next, out));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_spatial_falloff", |mut caller: Caller<'_, Guest>, p0: u32, p1: f32| -> f32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let distance = p1 as f32;
        let f_ = e.array(p0, 1, 28, |e, at| g_zgx_falloff(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_spatial_falloff(f_, distance));
        e.kept = true;
        r
        }
    })?;
    l.func_wrap("zgx", "zgx_spatial_cone", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32| -> f32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let c = e.ptr(p0);
        let facing = e.ptr(p1);
        let to_listener = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_spatial_cone(c, facing, to_listener));
        e.kept = true;
        r
        }
    })?;
    l.func_wrap("zgx", "zgx_spatial_air_cutoff", |mut caller: Caller<'_, Guest>, p0: f32| -> f32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let distance = p0 as f32;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_spatial_air_cutoff(distance));
        e.kept = true;
        r
        }
    })?;
    l.func_wrap("zgx", "zgx_spatial_doppler", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: f32| -> f32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let factor = p4 as f32;
        let emitter = e.ptr(p0);
        let emitter_velocity = e.ptr(p1);
        let listener = e.ptr(p2);
        let listener_velocity = e.ptr(p3);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_spatial_doppler(emitter, emitter_velocity, listener, listener_velocity, factor));
        e.kept = true;
        r
        }
    })?;
    l.func_wrap("zgx", "zgx_spatial_equal_power", |mut caller: Caller<'_, Guest>, p0: f32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let pan = p0 as f32;
        let out = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_spatial_equal_power(pan, out));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_spatial_vbap", |mut caller: Caller<'_, Guest>, p0: u32, p1: f32, p2: u32, p3: u64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let azimuth = p1 as f32;
        let len = p3 as usize;
        let speakers = e.ptr(p0);
        let gains = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_spatial_vbap(speakers, azimuth, gains, len));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_spatial_pan", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> f32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let l_ = e.ptr(p0);
        let point = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_spatial_pan(l_, point));
        e.kept = true;
        r
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_new", |mut caller: Caller<'_, Guest>, | -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_new());
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let scene = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_release(scene));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_background", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let rgba = p1 as u32;
        let on = p2 != 0;
        let scene = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_background(scene, rgba, on));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_look", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: f32, p4: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let shadows = p1 != 0;
        let tone_mapping = p2 as u32;
        let exposure = p3 as f32;
        let samples = p4 as u32;
        let scene = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_look(scene, shadows, tone_mapping, exposure, samples));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_exposure", |mut caller: Caller<'_, Guest>, p0: u32, p1: f32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let stops = p1 as f32;
        let scene = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_exposure(scene, stops));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_set_camera", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let scene = e.handle(p0);
        let camera = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_set_camera(scene, camera));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_camera", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let scene = e.handle(p0);
        let out = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_camera(scene, out));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_camera_matrices", |mut caller: Caller<'_, Guest>, p0: u32, p1: f32, p2: u32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let aspect = p1 as f32;
        let camera = e.ptr(p0);
        let view = e.ptr(p2);
        let projection = e.ptr(p3);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_camera_matrices(camera, aspect, view, projection));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_add", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u64, p4: u32| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let parent = p3 as u64;
        let scene = e.handle(p0);
        let shape = e.ptr(p1);
        let material = e.ptr(p2);
        let transform = e.ptr(p4);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_add(scene, shape, material, parent, transform));
        e.kept = true;
        r as u64
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_add_triangles", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u64, p4: u32, p5: u32, p6: u32, p7: u32| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let parent = p3 as u64;
        let scene = e.handle(p0);
        let triangles = e.array(p1, 1, 200, |e, at| g_zgx_triangles(e, at));
        let material = e.ptr(p2);
        let transform = e.ptr(p4);
        let calls0 = Calls::shared(e.plugin(), [p5, 0, 0, 0, 0, 0, 0, 0], p6, p7);
        let error = if p5 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_add_triangles(scene, triangles, material, parent, transform, error, data, user));
        e.kept = true;
        r as u64
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_remove", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let object = p1 as u64;
        let scene = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_remove(scene, object));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_set_transform", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let object = p1 as u64;
        let scene = e.handle(p0);
        let transform = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_set_transform(scene, object, transform));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_set_material", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let object = p1 as u64;
        let scene = e.handle(p0);
        let material = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_set_material(scene, object, material));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_set_visible", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let object = p1 as u64;
        let visible = p2 != 0;
        let scene = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_set_visible(scene, object, visible));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_parent", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let object = p1 as u64;
        let scene = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_parent(scene, object));
        e.kept = true;
        r as u64
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_object", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32, p4: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let object = p1 as u64;
        let scene = e.handle(p0);
        let transform = e.ptr(p2);
        let material = e.ptr(p3);
        let visible = e.ptr(p4);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_object(scene, object, transform, material, visible));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_set_parent", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let object = p1 as u64;
        let parent = p2 as u64;
        let scene = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_set_parent(scene, object, parent));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_world_matrix", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let object = p1 as u64;
        let scene = e.handle(p0);
        let out = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_world_matrix(scene, object, out));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_set_skin", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32, p4: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let object = p1 as u64;
        let len = p4 as usize;
        let scene = e.handle(p0);
        let joints = e.ptr(p2);
        let inverse_binds = e.ptr(p3);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_set_skin(scene, object, joints, inverse_binds, len));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_set_double_sided", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let object = p1 as u64;
        let on = p2 != 0;
        let scene = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_set_double_sided(scene, object, on));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_set_alpha_cutoff", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: f32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let object = p1 as u64;
        let cutoff = p2 as f32;
        let scene = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_set_alpha_cutoff(scene, object, cutoff));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_set_morph_weights", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let object = p1 as u64;
        let len = p3 as usize;
        let scene = e.handle(p0);
        let weights = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_set_morph_weights(scene, object, weights, len));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_set_transmission", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let object = p1 as u64;
        let scene = e.handle(p0);
        let t = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_set_transmission(scene, object, t));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_set_clearcoat", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: f32, p3: f32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let object = p1 as u64;
        let factor = p2 as f32;
        let roughness = p3 as f32;
        let scene = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_set_clearcoat(scene, object, factor, roughness));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_set_specular", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: f32, p3: u32, p4: f32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let object = p1 as u64;
        let factor = p2 as f32;
        let ior = p4 as f32;
        let scene = e.handle(p0);
        let color = e.ptr(p3);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_set_specular(scene, object, factor, color, ior));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_transmission", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let object = p1 as u64;
        let scene = e.handle(p0);
        let out = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_transmission(scene, object, out));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_clearcoat", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let object = p1 as u64;
        let scene = e.handle(p0);
        let out = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_clearcoat(scene, object, out));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_specular", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let object = p1 as u64;
        let scene = e.handle(p0);
        let out = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_specular(scene, object, out));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_texture_decode", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32, p4: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let at_ = e.ptr(p0);
        let calls0 = Calls::shared(e.plugin(), [p2, 0, 0, 0, 0, 0, 0, 0], p3, p4);
        let error = if p2 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_texture_decode(at_, len, error, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_texture_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let texture = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_texture_release(texture));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_texture_size", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let texture = e.handle(p0);
        let out = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_texture_size(texture, out));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_texture_from_pixels", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u64, p4: u32, p5: u32, p6: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let width = p0 as u32;
        let height = p1 as u32;
        let len = p3 as usize;
        let pixels = e.ptr(p2);
        let calls0 = Calls::shared(e.plugin(), [p4, 0, 0, 0, 0, 0, 0, 0], p5, p6);
        let error = if p4 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_texture_from_pixels(width, height, pixels, len, error, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_set_map", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32, p4: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let object = p1 as u64;
        let map = p2 as u32;
        let scene = e.handle(p0);
        let texture = e.handle(p3);
        let placement = e.ptr(p4);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_set_map(scene, object, map, texture, placement));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_map", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let object = p1 as u64;
        let map = p2 as u32;
        let scene = e.handle(p0);
        let placement = e.ptr(p3);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_map(scene, object, map, placement));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_add_light", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let scene = e.handle(p0);
        let light = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_add_light(scene, light));
        e.kept = true;
        r as u64
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_set_light", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let id = p1 as u64;
        let scene = e.handle(p0);
        let light = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_set_light(scene, id, light));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_remove_light", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let id = p1 as u64;
        let scene = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_remove_light(scene, id));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_set_light_parent", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let light = p1 as u64;
        let parent = p2 as u64;
        let scene = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_set_light_parent(scene, light, parent));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_set_spot", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: f32, p4: f32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let light = p1 as u64;
        let inner = p3 as f32;
        let outer = p4 as f32;
        let scene = e.handle(p0);
        let direction = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_set_spot(scene, light, direction, inner, outer));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_pick", |mut caller: Caller<'_, Guest>, p0: u32, p1: f32, p2: f32, p3: f32, p4: f32, p5: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let x = p1 as f32;
        let y = p2 as f32;
        let width = p3 as f32;
        let height = p4 as f32;
        let scene = e.handle(p0);
        let out = e.ptr(p5);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_pick(scene, x, y, width, height, out));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_update", |mut caller: Caller<'_, Guest>, | {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_update());
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_environment_studio", |mut caller: Caller<'_, Guest>, | -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_environment_studio());
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_environment_load", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let path = e.ptr(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_environment_load(path, len));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_environment_from_hdr", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let at_ = e.ptr(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_environment_from_hdr(at_, len));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_environment_from_equirect", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let width = p0 as u32;
        let height = p1 as u32;
        let len = p3 as usize;
        let rgb = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_environment_from_equirect(width, height, rgb, len));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_environment_from_cube", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let side = p0 as u32;
        let len = p2 as usize;
        let faces = e.array(p1, 6, 4, |e, at| e.ptr(e.rd::<u32>(at)));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_environment_from_cube(side, faces, len));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_environment_ready", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let env = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_environment_ready(env));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_environment_error", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let env = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_environment_error(env, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_environment_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let env = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_environment_release(env));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_set_environment", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: f32, p3: f32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let intensity = p2 as f32;
        let degrees = p3 as f32;
        let scene = e.handle(p0);
        let env = e.handle(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_set_environment(scene, env, intensity, degrees));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_model_load", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let path = e.ptr(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_model_load(path, len));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_model_from_bytes", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let at_ = e.ptr(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_model_from_bytes(at_, len));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_model_ready", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let model = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_model_ready(model));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_model_error", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let model = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_model_error(model, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_model_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let model = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_model_release(model));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_model_clips", |mut caller: Caller<'_, Guest>, p0: u32| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let model = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_model_clips(model));
        e.kept = true;
        r as u64
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_model_clip", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32, p4: u32| -> f32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let index = p1 as usize;
        let model = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p2, 0, 0, 0, 0, 0, 0, 0], p3, p4);
        let f_ = if p2 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_model_clip(model, index, f_, data, user));
        e.kept = true;
        r
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_model_bounds", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let model = e.handle(p0);
        let out = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_model_bounds(model, out));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_add_model", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32, p4: f32| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let parent = p2 as u64;
        let fit = p4 as f32;
        let scene = e.handle(p0);
        let model = e.handle(p1);
        let transform = e.ptr(p3);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_add_model(scene, model, parent, transform, fit));
        e.kept = true;
        r as u64
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_model_clip", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u64, p4: u64, p5: f32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let group = p1 as u64;
        let len = p3 as usize;
        let index = p4 as i64;
        let seconds = p5 as f32;
        let scene = e.handle(p0);
        let name = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_model_clip(scene, group, name, len, index, seconds));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_model_cameras", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u64| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let group = p1 as u64;
        let room = p3 as usize;
        let scene = e.handle(p0);
        let out = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_model_cameras(scene, group, out, room));
        e.kept = true;
        r as u64
        }
    })?;
    #[cfg(feature = "scene3d")]
    l.func_wrap("zgx", "zgx_scene_model_lights", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u64| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let group = p1 as u64;
        let room = p3 as usize;
        let scene = e.handle(p0);
        let out = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_scene_model_lights(scene, group, out, room));
        e.kept = true;
        r as u64
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_render", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32, p5: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let options = e.array(p0, 1, 160, |e, at| g_zgx_render_options(e, at));
        let out = e.ptr(p5);
        let calls0 = Calls::shared(e.plugin(), [p1, p2, 0, 0, 0, 0, 0, 0], p3, p4);
        let progress = if p1 == 0 { ptr::null_mut() } else { t_zgx_render_progress_fn::<0> as *mut c_void };
        let error = if p2 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<1> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_render(options, progress, error, data, user, out));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_render_view", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32, p5: u32, p6: u32, p7: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let c = e.ptr(p0);
        let options = e.array(p1, 1, 160, |e, at| g_zgx_render_options(e, at));
        let out = e.ptr(p7);
        let calls0 = Calls::shared(e.plugin(), [p2, p3, p4, 0, 0, 0, 0, 0], p5, p6);
        let build = if p2 == 0 { ptr::null_mut() } else { t_zgx_video_view_fn::<0> as *mut c_void };
        let progress = if p3 == 0 { ptr::null_mut() } else { t_zgx_render_progress_fn::<1> as *mut c_void };
        let error = if p4 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<2> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_render_view(c, options, build, progress, error, data, user, out));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_render_still", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32, p4: u32, p5: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let frame = p1 as u64;
        let max_width = p2 as u32;
        let options = e.array(p0, 1, 160, |e, at| g_zgx_render_options(e, at));
        let calls0 = Calls::shared(e.plugin(), [p3, 0, 0, 0, 0, 0, 0, 0], p4, p5);
        let error = if p3 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_render_still(options, frame, max_width, error, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_still_pixels", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let still = e.handle(p0);
        let size = e.ptr(p1);
        let mut w2: usize = 0;
        let len = if p2 == 0 { ptr::null_mut() } else { &mut w2 as *mut usize as *mut c_void };
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_still_pixels(still, size, len));
        e.kept = true;
        if p2 != 0 { e.wr(p2, w2 as u64); }
        e.out(r as *const c_void, (w2) * 1, 1)
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_still_write_png", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let still = e.handle(p0);
        let path = g_zgx_str(&mut e, p1);
        let calls0 = Calls::shared(e.plugin(), [p2, 0, 0, 0, 0, 0, 0, 0], p3, p4);
        let error = if p2 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_still_write_png(still, path, error, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_still_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let still = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_still_release(still));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_compositions", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32, p5: u32, p6: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let script = g_zgx_str(&mut e, p0);
        let selected = g_zgx_str(&mut e, p1);
        let props = g_zgx_str(&mut e, p2);
        let calls0 = Calls::shared(e.plugin(), [p3, p4, 0, 0, 0, 0, 0, 0], p5, p6);
        let each = if p3 == 0 { ptr::null_mut() } else { t_zgx_composition_fn::<0> as *mut c_void };
        let error = if p4 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<1> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_compositions(script, selected, props, each, error, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_stage_new", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let options = e.array(p0, 1, 40, |e, at| g_zgx_stage_options(e, at));
        let calls0 = Calls::shared(e.plugin(), [p1, p2, 0, 0, 0, 0, 0, 0], p3, p4);
        let build = if p1 == 0 { ptr::null_mut() } else { t_zgx_stage_fn::<0> as *mut c_void };
        let error = if p2 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<1> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_stage_new(options, build, error, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_stage_frame", |mut caller: Caller<'_, Guest>, p0: u32| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let stage = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_stage_frame(stage));
        e.kept = true;
        r as u64
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_stage_time_of", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64| -> f64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let frame = p1 as u64;
        let stage = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_stage_time_of(stage, frame));
        e.kept = true;
        r
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_stage_pixel_size", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let stage = e.handle(p0);
        let out = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_stage_pixel_size(stage, out));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_stage_step", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32, p4: u32, p5: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let to = p1 != 0;
        let frame = p2 as u64;
        let stage = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p3, 0, 0, 0, 0, 0, 0, 0], p4, p5);
        let error = if p3 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_stage_step(stage, to, frame, error, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_stage_settle", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let stage = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_stage_settle(stage));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_stage_draw", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32, p4: u32, p5: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let stage = e.handle(p0);
        let out = e.ptr(p1);
        let calls0 = Calls::shared(e.plugin(), [p3, 0, 0, 0, 0, 0, 0, 0], p4, p5);
        let error = if p3 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_stage_draw(stage, out, len, error, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_stage_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let stage = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_stage_release(stage));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_ticks", |mut caller: Caller<'_, Guest>, sret: u32, p0: f64, p1: f64, p2: u32, p3: f64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let fps = p0 as f64;
        let file_fps = p1 as f64;
        let samples = p2 as u32;
        let shutter = p3 as f64;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_ticks(fps, file_fps, samples, shutter));
        e.kept = true;
        e.wr(sret, r);
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_film_new", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32, p5: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let c = e.ptr(p0);
        let options = e.array(p1, 1, 160, |e, at| g_zgx_render_options(e, at));
        let calls0 = Calls::shared(e.plugin(), [p2, p3, 0, 0, 0, 0, 0, 0], p4, p5);
        let build = if p2 == 0 { ptr::null_mut() } else { t_zgx_video_view_fn::<0> as *mut c_void };
        let error = if p3 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<1> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_film_new(c, options, build, error, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_film_of_script", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let options = e.array(p0, 1, 160, |e, at| g_zgx_render_options(e, at));
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let error = if p1 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_film_of_script(options, error, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_film_frames", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let film = e.handle(p0);
        let out = e.ptr(p1);
        let at_ = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_film_frames(film, out, at_));
        e.kept = true;
        r as u64
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_film_stage", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let film = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_film_stage(film));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_film_step_to", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32, p4: u32, p5: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let frame = p1 as u64;
        let composition = p2 != 0;
        let film = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p3, 0, 0, 0, 0, 0, 0, 0], p4, p5);
        let error = if p3 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_film_step_to(film, frame, composition, error, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_film_skips_frames", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let film = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_film_skips_frames(film));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_film_draw", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: f64, p3: u32, p4: u64, p5: u32, p6: u32, p7: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let frame = p1 as u64;
        let hold_timeout = p2 as f64;
        let len = p4 as usize;
        let film = e.handle(p0);
        let out = e.ptr(p3);
        let calls0 = Calls::shared(e.plugin(), [p5, 0, 0, 0, 0, 0, 0, 0], p6, p7);
        let error = if p5 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_film_draw(film, frame, hold_timeout, out, len, error, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_film_composition", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let film = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_composition_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_film_composition(film, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_film_tracks", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let film = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_track_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_film_tracks(film, f_, data, user));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_film_audio", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let film = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_audio_clip_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_film_audio(film, f_, data, user));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_film_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let film = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_film_release(film));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_format_named", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let name = g_zgx_str(&mut e, p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_format_named(name));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_format_of_path", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let path = g_zgx_str(&mut e, p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_format_of_path(path));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_format_is", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let format = p0 as u32;
        let which = p1 as u32;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_format_is(format, which));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_ffmpeg", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let calls0 = Calls::shared(e.plugin(), [p0, 0, 0, 0, 0, 0, 0, 0], p1, p2);
        let f_ = if p0 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_ffmpeg(f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_concat", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32, p4: u32, p5: u32, p6: u32, p7: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let format = p3 as u32;
        let parts = e.array(p0, len as usize, 16, |e, at| g_zgx_str(e, at));
        let output = g_zgx_str(&mut e, p2);
        let audio = g_zgx_str(&mut e, p4);
        let calls0 = Calls::shared(e.plugin(), [p5, 0, 0, 0, 0, 0, 0, 0], p6, p7);
        let error = if p5 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_concat(parts, len, output, format, audio, error, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_entry_of", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let path = g_zgx_str(&mut e, p0);
        let calls0 = Calls::shared(e.plugin(), [p1, p2, 0, 0, 0, 0, 0, 0], p3, p4);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let error = if p2 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<1> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_entry_of(path, f_, error, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_watch_new", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32, p5: u32, p6: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let script = g_zgx_str(&mut e, p0);
        let calls0 = Calls::make(e.plugin(), [p1, p2, p3, 0, 0, 0, 0, 0], p4, p5, p6);
        let listed = if p1 == 0 { ptr::null_mut() } else { t_zgx_callback::<0> as *mut c_void };
        let failed = if p2 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<1> as *mut c_void };
        let error = if p3 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<2> as *mut c_void };
        let free = free_calls as *mut c_void;
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_watch_new(script, listed, failed, error, data, user, free));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_watch_compositions", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let watch = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let each = if p1 == 0 { ptr::null_mut() } else { t_zgx_composition_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_watch_compositions(watch, each, data, user));
        e.kept = true;
        r as u64
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_watch_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let watch = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_watch_release(watch));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_sink_start", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let options = e.array(p0, 1, 72, |e, at| g_zgx_encode_options(e, at));
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let error = if p1 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_sink_start(options, error, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_sink_push", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32, p4: u32, p5: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let sink = e.handle(p0);
        let pixels = e.ptr(p1);
        let calls0 = Calls::shared(e.plugin(), [p3, 0, 0, 0, 0, 0, 0, 0], p4, p5);
        let error = if p3 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_sink_push(sink, pixels, len, error, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_sink_finish", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let sink = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let error = if p1 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_sink_finish(sink, error, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_sound_decode", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let path = g_zgx_str(&mut e, p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let error = if p1 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_sound_decode(path, error, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_sound_new", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let samples = e.ptr(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_sound_new(samples, len));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_sound_samples", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let sound = e.handle(p0);
        let mut w1: usize = 0;
        let len = if p1 == 0 { ptr::null_mut() } else { &mut w1 as *mut usize as *mut c_void };
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_sound_samples(sound, len));
        e.kept = true;
        if p1 != 0 { e.wr(p1, w1 as u64); }
        e.out(r as *const c_void, (w1) * 4, 4)
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_sound_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let sound = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_sound_release(sound));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_bars", |mut caller: Caller<'_, Guest>, p0: u32, p1: f64, p2: u32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let seconds = p1 as f64;
        let sound = e.handle(p0);
        let bars = e.array(p2, 1, 24, |e, at| g_zgx_bars(e, at));
        let out = e.ptr(p3);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_bars(sound, seconds, bars, out));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_level", |mut caller: Caller<'_, Guest>, p0: u32, p1: f64, p2: f32| -> f32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let seconds = p1 as f64;
        let floor_db = p2 as f32;
        let sound = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_level(sound, seconds, floor_db));
        e.kept = true;
        r
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_waveform", |mut caller: Caller<'_, Guest>, p0: u32, p1: f64, p2: f64, p3: u32, p4: u64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let seconds = p1 as f64;
        let span = p2 as f64;
        let count = p4 as usize;
        let sound = e.handle(p0);
        let out = e.ptr(p3);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_waveform(sound, seconds, span, out, count));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_mix", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: f64, p3: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let count = p1 as usize;
        let fps = p2 as f64;
        let frames = p3 as u64;
        let clips = e.array(p0, count as usize, 88, |e, at| g_zgx_audio_clip(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_mix(clips, count, fps, frames));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_write_wav", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32, p4: u32, p5: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let path = g_zgx_str(&mut e, p0);
        let samples = e.ptr(p1);
        let calls0 = Calls::shared(e.plugin(), [p3, 0, 0, 0, 0, 0, 0, 0], p4, p5);
        let error = if p3 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_write_wav(path, samples, len, error, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_captions", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let text = g_zgx_str(&mut e, p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_cue_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_captions(text, f_, data, user));
        e.kept = true;
        r as u64
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_ease", |mut caller: Caller<'_, Guest>, p0: u32, p1: f64| -> f64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let ease = p0 as u32;
        let x = p1 as f64;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_ease(ease, x));
        e.kept = true;
        r
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_interpolate", |mut caller: Caller<'_, Guest>, p0: f64, p1: u32, p2: u32, p3: u64, p4: u32, p5: u32, p6: u32, p7: u32| -> f64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let x = p0 as f64;
        let count = p3 as usize;
        let ease = p4 as u32;
        let clamp = p7 != 0;
        let input = e.ptr(p1);
        let output = e.ptr(p2);
        let calls0 = Calls::shared(e.plugin(), [p5, 0, 0, 0, 0, 0, 0, 0], p6, 0);
        let own = if p5 == 0 { ptr::null_mut() } else { t_zgx_ease_fn::<0> as *mut c_void };
        let data = calls0;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_interpolate(x, input, output, count, ease, own, data, clamp));
        e.kept = true;
        r
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_spring", |mut caller: Caller<'_, Guest>, p0: f64, p1: f64, p2: u32| -> f64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let frame = p0 as f64;
        let fps = p1 as f64;
        let spring = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_spring(frame, fps, spring));
        e.kept = true;
        r
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_player_new", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: f32, p3: u32, p4: u32, p5: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let scale = p2 as f32;
        let runtime = e.handle(p0);
        let path = g_zgx_str(&mut e, p1);
        let calls0 = Calls::shared(e.plugin(), [p3, 0, 0, 0, 0, 0, 0, 0], p4, p5);
        let error = if p3 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_player_new(runtime, path, scale, error, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_player_name", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let p = e.handle(p0);
        let mut w1: usize = 0;
        let len = if p1 == 0 { ptr::null_mut() } else { &mut w1 as *mut usize as *mut c_void };
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_player_name(p, len));
        e.kept = true;
        if p1 != 0 { e.wr(p1, w1 as u64); }
        e.out(r as *const c_void, (w1) * 1, 1)
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_player_listen", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let p = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_player_event_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_player_listen(p, f_, data, user));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_player_open", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u64, p4: u32, p5: u32, p6: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let frame = p3 as u64;
        let p = e.handle(p0);
        let id = g_zgx_str(&mut e, p1);
        let props = g_zgx_str(&mut e, p2);
        let calls0 = Calls::shared(e.plugin(), [p4, 0, 0, 0, 0, 0, 0, 0], p5, p6);
        let error = if p4 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_player_open(p, id, props, frame, error, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_player_seek", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let frame = p1 as u64;
        let p = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_player_seek(p, frame));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_player_set", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let which = p1 as u32;
        let on = p2 != 0;
        let p = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_player_set(p, which, on));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_player_reload", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let p = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_player_reload(p));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_player_frame", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let p = e.handle(p0);
        let playing = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_player_frame(p, playing));
        e.kept = true;
        r as u64
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_player_error", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let p = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_player_error(p, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_player_composition", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let p = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_composition_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_player_composition(p, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_player_tracks", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let p = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_track_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_player_tracks(p, f_, data, user));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "video")]
    l.func_wrap("zgx", "zgx_video_player_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let p = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_video_player_release(p));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_drag_export_item", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let kind = p1 as u32;
        let out = e.handle(p0);
        let bytes = g_zgx_str(&mut e, p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_drag_export_item(out, kind, bytes));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_area_events", |mut caller: Caller<'_, Guest>, | {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_area_events());
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_copy_answer", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let has_html = p3 != 0;
        let out = e.handle(p0);
        let text = g_zgx_str(&mut e, p1);
        let html = g_zgx_str(&mut e, p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_copy_answer(out, text, html, has_html));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_copy_answer_type", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let out = e.handle(p0);
        let mime = g_zgx_str(&mut e, p1);
        let text = g_zgx_str(&mut e, p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_copy_answer_type(out, mime, text));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_bitmap_alpha", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let w = p0 as u32;
        let h_ = p1 as u32;
        let calls0 = Calls::shared(e.plugin(), [p2, 0, 0, 0, 0, 0, 0, 0], p3, p4);
        let alpha = if p2 == 0 { ptr::null_mut() } else { t_zgx_alpha_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_bitmap_alpha(w, h_, alpha, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_bitmap_rgba", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let w = p0 as u32;
        let h_ = p1 as u32;
        let len = p3 as usize;
        let pixels = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_bitmap_rgba(w, h_, pixels, len));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_decode_image", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32, p4: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let bytes = e.ptr(p0);
        let calls0 = Calls::shared(e.plugin(), [p2, 0, 0, 0, 0, 0, 0, 0], p3, p4);
        let why = if p2 == 0 { ptr::null_mut() } else { t_zgx_media_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_decode_image(bytes, len, why, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_bitmap_size", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let bitmap = e.handle(p0);
        let out = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_bitmap_size(bitmap, out));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_bitmap_pixels", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let bitmap = e.handle(p0);
        let out = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_bitmap_pixels(bitmap, out, len));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_bitmap_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let bitmap = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_bitmap_release(bitmap));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_image_size", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32, p4: u32, p5: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let path = e.ptr(p0);
        let out = e.ptr(p2);
        let calls0 = Calls::shared(e.plugin(), [p3, 0, 0, 0, 0, 0, 0, 0], p4, p5);
        let why = if p3 == 0 { ptr::null_mut() } else { t_zgx_media_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_image_size(path, len, out, why, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_shader_new", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: f32, p3: u32, p4: u32, p5: u32, p6: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let fps = p2 as f32;
        let layer = p3 != 0;
        let source = e.ptr(p0);
        let calls0 = Calls::shared(e.plugin(), [p4, 0, 0, 0, 0, 0, 0, 0], p5, p6);
        let why = if p4 == 0 { ptr::null_mut() } else { t_zgx_media_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_shader_new(source, len, fps, layer, why, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_shader_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let shader = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_shader_release(shader));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_layer_shader_with", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: f32, p3: u32, p4: u64, p5: u32, p6: u64, p7: u32, p8: u64, p9: u32, p10: u64, p11: u32, p12: u32, p13: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let fps = p2 as f32;
        let passes_len = p4 as usize;
        let images_len = p6 as usize;
        let views_len = p8 as usize;
        let geometry_len = p10 as usize;
        let source = e.ptr(p0);
        let passes = e.array(p3, passes_len as usize, 56, |e, at| g_zgx_shader_pass(e, at));
        let images = e.array(p5, images_len as usize, 24, |e, at| g_zgx_shader_image(e, at));
        let views = e.array(p7, views_len as usize, 24, |e, at| g_zgx_shader_view(e, at));
        let geometry = e.ptr(p9);
        let calls0 = Calls::shared(e.plugin(), [p11, 0, 0, 0, 0, 0, 0, 0], p12, p13);
        let why = if p11 == 0 { ptr::null_mut() } else { t_zgx_media_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_layer_shader_with(source, len, fps, passes, passes_len, images, images_len, views, views_len, geometry, geometry_len, why, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_path_new", |mut caller: Caller<'_, Guest>, | -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_path_new());
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_path_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let path = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_path_release(path));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_path_move", |mut caller: Caller<'_, Guest>, p0: u32, p1: f32, p2: f32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let x = p1 as f32;
        let y = p2 as f32;
        let path = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_path_move(path, x, y));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_path_line", |mut caller: Caller<'_, Guest>, p0: u32, p1: f32, p2: f32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let x = p1 as f32;
        let y = p2 as f32;
        let path = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_path_line(path, x, y));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_path_quad", |mut caller: Caller<'_, Guest>, p0: u32, p1: f32, p2: f32, p3: f32, p4: f32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let cx = p1 as f32;
        let cy = p2 as f32;
        let x = p3 as f32;
        let y = p4 as f32;
        let path = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_path_quad(path, cx, cy, x, y));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_path_cubic", |mut caller: Caller<'_, Guest>, p0: u32, p1: f32, p2: f32, p3: f32, p4: f32, p5: f32, p6: f32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let ax = p1 as f32;
        let ay = p2 as f32;
        let bx = p3 as f32;
        let by = p4 as f32;
        let x = p5 as f32;
        let y = p6 as f32;
        let path = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_path_cubic(path, ax, ay, bx, by, x, y));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_path_arc", |mut caller: Caller<'_, Guest>, p0: u32, p1: f32, p2: f32, p3: f32, p4: f32, p5: f32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let cx = p1 as f32;
        let cy = p2 as f32;
        let r_ = p3 as f32;
        let start = p4 as f32;
        let sweep = p5 as f32;
        let path = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_path_arc(path, cx, cy, r_, start, sweep));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_path_rect", |mut caller: Caller<'_, Guest>, p0: u32, p1: f32, p2: f32, p3: f32, p4: f32, p5: f32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let x = p1 as f32;
        let y = p2 as f32;
        let w = p3 as f32;
        let h_ = p4 as f32;
        let r_ = p5 as f32;
        let path = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_path_rect(path, x, y, w, h_, r_));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_path_ellipse", |mut caller: Caller<'_, Guest>, p0: u32, p1: f32, p2: f32, p3: f32, p4: f32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let x = p1 as f32;
        let y = p2 as f32;
        let w = p3 as f32;
        let h_ = p4 as f32;
        let path = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_path_ellipse(path, x, y, w, h_));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_path_close", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let path = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_path_close(path));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_path_append", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let path = e.handle(p0);
        let other = e.handle(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_path_append(path, other));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_path_transform", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let path = e.handle(p0);
        let m = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_path_transform(path, m));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_brush_linear", |mut caller: Caller<'_, Guest>, p0: f32, p1: f32, p2: f32, p3: f32, p4: u32, p5: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let x1 = p0 as f32;
        let y1 = p1 as f32;
        let x2 = p2 as f32;
        let y2 = p3 as f32;
        let n_ = p5 as usize;
        let colors = e.ptr(p4);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_brush_linear(x1, y1, x2, y2, colors, n_));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_brush_radial", |mut caller: Caller<'_, Guest>, p0: f32, p1: f32, p2: f32, p3: f32, p4: u32, p5: u64, p6: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let cx = p0 as f32;
        let cy = p1 as f32;
        let r_ = p2 as f32;
        let ry = p3 as f32;
        let n_ = p5 as usize;
        let colors = e.ptr(p4);
        let transform = e.ptr(p6);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_brush_radial(cx, cy, r_, ry, colors, n_, transform));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_brush_conic", |mut caller: Caller<'_, Guest>, p0: f32, p1: f32, p2: f32, p3: u32, p4: u64, p5: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let cx = p0 as f32;
        let cy = p1 as f32;
        let angle = p2 as f32;
        let n_ = p4 as usize;
        let colors = e.ptr(p3);
        let transform = e.ptr(p5);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_brush_conic(cx, cy, angle, colors, n_, transform));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_brush_at", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let n_ = p2 as usize;
        let brush = e.handle(p0);
        let offsets = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_brush_at(brush, offsets, n_));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_brush_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let brush = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_brush_release(brush));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_canvas_rect", |mut caller: Caller<'_, Guest>, p0: u32, p1: f32, p2: f32, p3: f32, p4: f32, p5: u32, p6: f32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let x = p1 as f32;
        let y = p2 as f32;
        let w = p3 as f32;
        let h_ = p4 as f32;
        let radius = p6 as f32;
        let drawing = e.handle(p0);
        let paint = e.array(p5, 1, 12, |e, at| g_zgx_paint(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_canvas_rect(drawing, x, y, w, h_, paint, radius));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_canvas_circle", |mut caller: Caller<'_, Guest>, p0: u32, p1: f32, p2: f32, p3: f32, p4: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let cx = p1 as f32;
        let cy = p2 as f32;
        let r_ = p3 as f32;
        let drawing = e.handle(p0);
        let paint = e.array(p4, 1, 12, |e, at| g_zgx_paint(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_canvas_circle(drawing, cx, cy, r_, paint));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_canvas_line", |mut caller: Caller<'_, Guest>, p0: u32, p1: f32, p2: f32, p3: f32, p4: f32, p5: u32, p6: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let x1 = p1 as f32;
        let y1 = p2 as f32;
        let x2 = p3 as f32;
        let y2 = p4 as f32;
        let drawing = e.handle(p0);
        let paint = e.array(p5, 1, 12, |e, at| g_zgx_paint(e, at));
        let stroke = e.array(p6, 1, 48, |e, at| g_zgx_stroke(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_canvas_line(drawing, x1, y1, x2, y2, paint, stroke));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_canvas_fill", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let even_odd = p3 != 0;
        let drawing = e.handle(p0);
        let path = e.handle(p1);
        let paint = e.array(p2, 1, 12, |e, at| g_zgx_paint(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_canvas_fill(drawing, path, paint, even_odd));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_canvas_stroke", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let drawing = e.handle(p0);
        let path = e.handle(p1);
        let paint = e.array(p2, 1, 12, |e, at| g_zgx_paint(e, at));
        let stroke = e.array(p3, 1, 48, |e, at| g_zgx_stroke(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_canvas_stroke(drawing, path, paint, stroke));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_canvas_image", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u64, p4: f32, p5: f32, p6: f32, p7: f32, p8: u32, p9: f32, p10: f32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p3 as usize;
        let x = p4 as f32;
        let y = p5 as f32;
        let w = p6 as f32;
        let h_ = p7 as f32;
        let fit = p8 as u32;
        let radius = p9 as f32;
        let opacity = p10 as f32;
        let drawing = e.handle(p0);
        let bitmap = e.handle(p1);
        let path = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_canvas_image(drawing, bitmap, path, len, x, y, w, h_, fit, radius, opacity));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_canvas_shadow", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: f32, p3: f32, p4: f32, p5: f32, p6: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let x = p2 as f32;
        let y = p3 as f32;
        let blur = p4 as f32;
        let spread = p5 as f32;
        let drawing = e.handle(p0);
        let path = e.handle(p1);
        let paint = e.array(p6, 1, 12, |e, at| g_zgx_paint(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_canvas_shadow(drawing, path, x, y, blur, spread, paint));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_canvas_clip", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let drawing = e.handle(p0);
        let path = e.handle(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_canvas_clip(drawing, path));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_canvas_restore", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let drawing = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_canvas_restore(drawing));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_canvas_text", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: f32, p4: f32, p5: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let x = p3 as f32;
        let y = p4 as f32;
        let drawing = e.handle(p0);
        let text = e.ptr(p1);
        let style = e.array(p5, 1, 64, |e, at| g_zgx_text_style(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_canvas_text(drawing, text, len, x, y, style));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_canvas_measure_text", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let text = e.ptr(p0);
        let style = e.array(p2, 1, 64, |e, at| g_zgx_text_style(e, at));
        let out = e.ptr(p3);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_canvas_measure_text(text, len, style, out));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_render_canvas", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32, p5: u32, p6: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let runtime = e.handle(p0);
        let render = e.array(p1, 1, 40, |e, at| g_zgx_render(e, at));
        let calls0 = Calls::shared(e.plugin(), [p2, p3, p4, 0, 0, 0, 0, 0], p5, p6);
        let draw = if p2 == 0 { ptr::null_mut() } else { t_zgx_draw_fn::<0> as *mut c_void };
        let done = if p3 == 0 { ptr::null_mut() } else { t_zgx_media_text_fn::<1> as *mut c_void };
        let why = if p4 == 0 { ptr::null_mut() } else { t_zgx_media_text_fn::<2> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_render_canvas(runtime, render, draw, done, why, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_render_canvas_bitmap", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32, p5: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let runtime = e.handle(p0);
        let render = e.array(p1, 1, 40, |e, at| g_zgx_render(e, at));
        let calls0 = Calls::shared(e.plugin(), [p2, p3, 0, 0, 0, 0, 0, 0], p4, p5);
        let draw = if p2 == 0 { ptr::null_mut() } else { t_zgx_draw_fn::<0> as *mut c_void };
        let why = if p3 == 0 { ptr::null_mut() } else { t_zgx_media_text_fn::<1> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_render_canvas_bitmap(runtime, render, draw, why, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_fx_new", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u64, p4: u32, p5: u64, p6: u32, p7: u32, p8: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let name_len = p1 as usize;
        let preset_len = p3 as usize;
        let len = p5 as usize;
        let name = e.ptr(p0);
        let preset = e.ptr(p2);
        let fields = e.array(p4, len as usize, 40, |e, at| g_zgx_fx_field(e, at));
        let calls0 = Calls::shared(e.plugin(), [p6, 0, 0, 0, 0, 0, 0, 0], p7, p8);
        let why = if p6 == 0 { ptr::null_mut() } else { t_zgx_media_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_fx_new(name, name_len, preset, preset_len, fields, len, why, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_fx_fire", |mut caller: Caller<'_, Guest>, p0: u32, p1: f32, p2: f32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let x = p1 as f32;
        let y = p2 as f32;
        let fx = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_fx_fire(fx, x, y));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_fx_info", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let fx = e.handle(p0);
        let out = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_fx_info(fx, out));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_fx_source", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let fx = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_media_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_fx_source(fx, f_, data, user));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_fx_name", |mut caller: Caller<'_, Guest>, p0: u64, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let at_ = p0 as usize;
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_media_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_fx_name(at_, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_fx_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let fx = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_fx_release(fx));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_gpu_view_new", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let calls0 = Calls::make(e.plugin(), [p0, p1, 0, 0, 0, 0, 0, 0], p3, p4, p2);
        let paint = if p0 == 0 { ptr::null_mut() } else { t_zgx_gpu_frame_fn::<0> as *mut c_void };
        let retire = if p1 == 0 { ptr::null_mut() } else { t_zgx_gpu_frame_fn::<1> as *mut c_void };
        let free = free_calls as *mut c_void;
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_gpu_view_new(paint, retire, free, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_gpu_view_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let view = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_gpu_view_release(view));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_gpu_view_invalidate", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let view = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_gpu_view_invalidate(view));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_gpu_view_animate", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let animating = p1 != 0;
        let view = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_gpu_view_animate(view, animating));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_gpu_view_set_opaque", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let opaque = p1 != 0;
        let view = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_gpu_view_set_opaque(view, opaque));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_gpu_view_backend", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let view = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_gpu_view_backend(view));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_gpu_view_of", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let view = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_gpu_view_of(view));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_toast", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let runtime = e.handle(p0);
        let toast = e.array(p1, 1, 80, |e, at| g_zgx_toast_spec(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_toast(runtime, toast));
        e.kept = true;
        r as u64
        }
    })?;
    l.func_wrap("zgx", "zgx_dismiss_toast", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let id = p1 as u64;
        let runtime = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_dismiss_toast(runtime, id));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_clear_toasts", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let runtime = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_clear_toasts(runtime));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_toasts_showing", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let runtime = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_toast_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_toasts_showing(runtime, f_, data, user));
        e.kept = true;
        r as u64
        }
    })?;
    l.func_wrap("zgx", "zgx_set_tooltip_timing", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let timing = e.ptr(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_set_tooltip_timing(timing));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_area_overlays", |mut caller: Caller<'_, Guest>, | {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_area_overlays());
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_ids_on", |mut caller: Caller<'_, Guest>, | {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ids_on());
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_clipboard_read", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let calls0 = Calls::shared(e.plugin(), [p0, 0, 0, 0, 0, 0, 0, 0], p1, p2);
        let f_ = if p0 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_clipboard_read(f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_clipboard_write", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let at_ = e.ptr(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_clipboard_write(at_, len));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_clipboard_read_html", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let calls0 = Calls::shared(e.plugin(), [p0, 0, 0, 0, 0, 0, 0, 0], p1, p2);
        let f_ = if p0 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_clipboard_read_html(f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_clipboard_read_type", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32, p4: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let mime = e.ptr(p0);
        let calls0 = Calls::shared(e.plugin(), [p2, 0, 0, 0, 0, 0, 0, 0], p3, p4);
        let f_ = if p2 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_clipboard_read_type(mime, len, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_clipboard_write_content", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let content = e.array(p0, 1, 64, |e, at| g_zgx_clipboard(e, at));
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let done = if p1 == 0 { ptr::null_mut() } else { t_zgx_done_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_clipboard_write_content(content, done, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_clipboard_write_html", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let text = g_zgx_str(&mut e, p0);
        let html = g_zgx_str(&mut e, p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_clipboard_write_html(text, html));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_clipboard_read_image", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let calls0 = Calls::shared(e.plugin(), [p0, 0, 0, 0, 0, 0, 0, 0], p1, p2);
        let f_ = if p0 == 0 { ptr::null_mut() } else { t_zgx_bitmap_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_clipboard_read_image(f_, data, user));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_clipboard_write_image", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let bitmap = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let done = if p1 == 0 { ptr::null_mut() } else { t_zgx_done_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_clipboard_write_image(bitmap, done, data, user));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_open_url", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let at_ = e.ptr(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_open_url(at_, len));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_badge", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let at_ = e.ptr(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_badge(at_, len));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_notify", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u64, p4: u32, p5: u64, p6: u32, p7: u32, p8: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let title_len = p1 as usize;
        let body_len = p3 as usize;
        let tag_len = p5 as usize;
        let title = e.ptr(p0);
        let body = e.ptr(p2);
        let tag = e.ptr(p4);
        let calls0 = Calls::shared(e.plugin(), [p6, 0, 0, 0, 0, 0, 0, 0], p7, p8);
        let done = if p6 == 0 { ptr::null_mut() } else { t_zgx_notified_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_notify(title, title_len, body, body_len, tag, tag_len, done, data, user));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_notification_clicked", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32, p4: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let tag_len = p1 as usize;
        let tag = e.ptr(p0);
        let calls0 = Calls::shared(e.plugin(), [p2, 0, 0, 0, 0, 0, 0, 0], p3, p4);
        let f_ = if p2 == 0 { ptr::null_mut() } else { t_zgx_callback::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_notification_clicked(tag, tag_len, f_, data, user));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_open_files", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let picker = e.array(p0, 1, 72, |e, at| g_zgx_picker(e, at));
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let done = if p1 == 0 { ptr::null_mut() } else { t_zgx_paths_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_open_files(picker, done, data, user));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_save_file", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let picker = e.array(p0, 1, 72, |e, at| g_zgx_picker(e, at));
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let done = if p1 == 0 { ptr::null_mut() } else { t_zgx_paths_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_save_file(picker, done, data, user));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_open_folder", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let picker = e.array(p0, 1, 72, |e, at| g_zgx_picker(e, at));
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let done = if p1 == 0 { ptr::null_mut() } else { t_zgx_paths_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_open_folder(picker, done, data, user));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "fetch")]
    l.func_wrap("zgx", "zgx_fetch", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let runtime = e.handle(p0);
        let request = e.array(p1, 1, 104, |e, at| g_zgx_request(e, at));
        let calls = e.array(p2, 1, 24, |e, at| g_zgx_fetch_calls(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_fetch(runtime, request, calls));
        e.kept = true;
        r as u64
        }
    })?;
    #[cfg(feature = "fetch")]
    l.func_wrap("zgx", "zgx_fetch_cancel", |mut caller: Caller<'_, Guest>, p0: u64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let id = p0 as u64;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_fetch_cancel(id));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_prefers", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let runtime = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_prefers(runtime));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_modifiers", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let runtime = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_modifiers(runtime));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_on_open", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let calls0 = Calls::shared(e.plugin(), [p0, 0, 0, 0, 0, 0, 0, 0], p1, p2);
        let f_ = if p0 == 0 { ptr::null_mut() } else { t_zgx_open_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_on_open(f_, data, user));
        e.kept = true;
        r as u64
        }
    })?;
    l.func_wrap("zgx", "zgx_on_open_release", |mut caller: Caller<'_, Guest>, p0: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let id = p0 as u64;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_on_open_release(id));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_open_urls", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let count = p1 as usize;
        let urls = e.array(p0, count as usize, 16, |e, at| g_zgx_str(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_open_urls(urls, count));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_folder_grant", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let path = g_zgx_str(&mut e, p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_folder_grant(path, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_folder_resolve", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32, p4: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let grant = e.ptr(p0);
        let calls0 = Calls::shared(e.plugin(), [p2, 0, 0, 0, 0, 0, 0, 0], p3, p4);
        let f_ = if p2 == 0 { ptr::null_mut() } else { t_zgx_resolved_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_folder_resolve(grant, len, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_folder_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let path = g_zgx_str(&mut e, p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_folder_release(path));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "socket")]
    l.func_wrap("zgx", "zgx_socket_open", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32, p5: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let runtime = e.handle(p0);
        let options = e.array(p1, 1, 88, |e, at| g_zgx_socket_options(e, at));
        let calls0 = Calls::make(e.plugin(), [p2, 0, 0, 0, 0, 0, 0, 0], p3, p4, p5);
        let f_ = if p2 == 0 { ptr::null_mut() } else { t_zgx_socket_fn::<0> as *mut c_void };
        let free = free_calls as *mut c_void;
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_socket_open(runtime, options, f_, data, user, free));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    #[cfg(feature = "socket")]
    l.func_wrap("zgx", "zgx_socket_state", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let which = p1 as u32;
        let socket = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_socket_state(socket, which));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    #[cfg(feature = "socket")]
    l.func_wrap("zgx", "zgx_socket_send", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let binary = p3 != 0;
        let socket = e.handle(p0);
        let at_ = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_socket_send(socket, at_, len, binary));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "socket")]
    l.func_wrap("zgx", "zgx_socket_close", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let socket = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_socket_close(socket));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "socket")]
    l.func_wrap("zgx", "zgx_socket_reconnect", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let socket = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_socket_reconnect(socket));
        e.kept = true;
        }
    })?;
    #[cfg(feature = "socket")]
    l.func_wrap("zgx", "zgx_socket_error", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let socket = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_socket_error(socket, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    #[cfg(feature = "socket")]
    l.func_wrap("zgx", "zgx_socket_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let socket = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_socket_release(socket));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_headless_save_into", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let headless = e.handle(p0);
        let dir = g_zgx_str(&mut e, p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_headless_save_into(headless, dir));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_headless_click_notification", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let headless = e.handle(p0);
        let tag = g_zgx_str(&mut e, p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_headless_click_notification(headless, tag));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_headless_download", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let calls0 = Calls::shared(e.plugin(), [p0, 0, 0, 0, 0, 0, 0, 0], p1, p2);
        let f_ = if p0 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_headless_download(f_, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    #[cfg(feature = "socket")]
    l.func_wrap("zgx", "zgx_headless_sockets", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let echo = p1 != 0;
        let headless = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_headless_sockets(headless, echo));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_theme_default", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let runtime = e.handle(p0);
        let name = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_theme_default(runtime, name, len));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_theme_register", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32, p4: u32, p5: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let runtime = e.handle(p0);
        let json = e.ptr(p1);
        let calls0 = Calls::shared(e.plugin(), [p3, 0, 0, 0, 0, 0, 0, 0], p4, p5);
        let f_ = if p3 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_theme_register(runtime, json, len, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_theme_names", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let runtime = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_theme_names(runtime, f_, data, user));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_theme_current", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let runtime = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_theme_current(runtime, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_theme_follow_system", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32, p4: u64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let dark_len = p2 as usize;
        let light_len = p4 as usize;
        let runtime = e.handle(p0);
        let dark = e.ptr(p1);
        let light = e.ptr(p3);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_theme_follow_system(runtime, dark, dark_len, light, light_len));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_theme_get", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32, p5: u32, p6: u32, p7: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let token = p1 as u32;
        let runtime = e.handle(p0);
        let color = e.ptr(p2);
        let number = e.ptr(p3);
        let calls0 = Calls::shared(e.plugin(), [p4, p5, 0, 0, 0, 0, 0, 0], p6, p7);
        let text = if p4 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let shadows = if p5 == 0 { ptr::null_mut() } else { t_zgx_token_shadows_fn::<1> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_theme_get(runtime, token, color, number, text, shadows, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_effect_new", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let runtime = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_callback::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_effect_new(runtime, f_, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_effect_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let effect = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_effect_release(effect));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_batch", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let runtime = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_callback::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_batch(runtime, f_, data, user));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_timer_new", |mut caller: Caller<'_, Guest>, p0: f64, p1: u32, p2: u32, p3: u32, p4: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let ms = p0 as f64;
        let repeat = p1 != 0;
        let calls0 = Calls::shared(e.plugin(), [p2, 0, 0, 0, 0, 0, 0, 0], p3, p4);
        let f_ = if p2 == 0 { ptr::null_mut() } else { t_zgx_tick_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_timer_new(ms, repeat, f_, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_timer_running", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let timer = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_timer_running(timer));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_timer_stop", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let timer = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_timer_stop(timer));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_now", |mut caller: Caller<'_, Guest>, | -> f64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_now());
        e.kept = true;
        r
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_new", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let runtime = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_new(runtime));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let ref_ = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_release(ref_));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_count", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let ref_ = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_count(ref_));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_selector", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let cap = p2 as usize;
        let ref_ = e.handle(p0);
        let out = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_selector(ref_, out, cap));
        e.kept = true;
        r as u64
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_bounds", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let ref_ = e.handle(p0);
        let out = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_bounds(ref_, out));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_hold_out", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let ref_ = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_hold_out(ref_));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_focus", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let scroll = p1 != 0;
        let ref_ = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_focus(ref_, scroll));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_blur", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let ref_ = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_blur(ref_));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_select_all", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let ref_ = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_select_all(ref_));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_scroll_into_view", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let block = p1 as u32;
        let inline_ = p2 as u32;
        let animate = p3 as i32;
        let ref_ = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_scroll_into_view(ref_, block, inline_, animate));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_scroll_to_row", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let index = p1 as u64;
        let align = p2 as u32;
        let ref_ = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_scroll_to_row(ref_, index, align));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_lock_pointer", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let ref_ = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_lock_pointer(ref_));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_unlock_pointer", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let ref_ = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_unlock_pointer(ref_));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_list_new", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let count = p2 as usize;
        let runtime = e.handle(p0);
        let items = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_list_new(runtime, items, count));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_list_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let list = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_list_release(list));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_list_len", |mut caller: Caller<'_, Guest>, p0: u32| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let list = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_list_len(list));
        e.kept = true;
        r as u64
        }
    })?;
    l.func_wrap("zgx", "zgx_list_at", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let index = p1 as u64;
        let list = e.handle(p0);
        let out = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_list_at(list, index, out));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_list_read", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let room = p2 as u64;
        let list = e.handle(p0);
        let out = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_list_read(list, out, room));
        e.kept = true;
        r as u64
        }
    })?;
    l.func_wrap("zgx", "zgx_list_index_of", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let word = p1 as u64;
        let list = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_list_index_of(list, word));
        e.kept = true;
        r as u64
        }
    })?;
    l.func_wrap("zgx", "zgx_list_push", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let word = p1 as u64;
        let list = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_list_push(list, word));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_list_insert", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let index = p1 as u64;
        let word = p2 as u64;
        let list = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_list_insert(list, index, word));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_list_remove", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let index = p1 as u64;
        let list = e.handle(p0);
        let out = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_list_remove(list, index, out));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_list_set", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let index = p1 as u64;
        let word = p2 as u64;
        let list = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_list_set(list, index, word));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_list_move", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let from = p1 as u64;
        let to = p2 as u64;
        let list = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_list_move(list, from, to));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_list_replace", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let count = p2 as usize;
        let list = e.handle(p0);
        let items = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_list_replace(list, items, count));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_selection", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let bytes = p1 != 0;
        let r_ = e.handle(p0);
        let out = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_selection(r_, bytes, out));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_set_selection", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u64, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let anchor = p1 as u64;
        let focus = p2 as u64;
        let bytes = p3 != 0;
        let r_ = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_set_selection(r_, anchor, focus, bytes));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_replace_selection", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let r_ = e.handle(p0);
        let text = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_replace_selection(r_, text, len));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_edit", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let edit = p1 as u32;
        let extend = p2 != 0;
        let r_ = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_edit(r_, edit, extend));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_history_limits", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let entries = p1 as u64;
        let bytes = p2 as u64;
        let r_ = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_history_limits(r_, entries, bytes));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_select_all_text", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let r_ = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_select_all_text(r_));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_copy", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let cut = p1 != 0;
        let r_ = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p2, 0, 0, 0, 0, 0, 0, 0], p3, p4);
        let f_ = if p2 == 0 { ptr::null_mut() } else { t_zgx_ref_copy_f::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_copy(r_, cut, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_range_boxes", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u64, p3: u32, p4: u32, p5: u64| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let start = p1 as u64;
        let end = p2 as u64;
        let bytes = p3 != 0;
        let cap = p5 as usize;
        let r_ = e.handle(p0);
        let out = e.ptr(p4);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_range_boxes(r_, start, end, bytes, out, cap));
        e.kept = true;
        r as u64
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_scroll_info", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let r_ = e.handle(p0);
        let out = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_scroll_info(r_, out));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_text_metrics", |mut caller: Caller<'_, Guest>, p0: u32, p1: f32, p2: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let width = p1 as f32;
        let r_ = e.handle(p0);
        let out = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_text_metrics(r_, width, out));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_snapshot", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let max_width = p1 as u32;
        let r_ = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_snapshot(r_, max_width));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_state_int_peek", |mut caller: Caller<'_, Guest>, p0: u32| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let state = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_int_peek(state));
        e.kept = true;
        r as u64
        }
    })?;
    l.func_wrap("zgx", "zgx_state_num_peek", |mut caller: Caller<'_, Guest>, p0: u32| -> f64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let state = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_num_peek(state));
        e.kept = true;
        r
        }
    })?;
    l.func_wrap("zgx", "zgx_state_bool_peek", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let state = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_bool_peek(state));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_state_str_peek", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let cap = p2 as usize;
        let state = e.handle(p0);
        let out = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_str_peek(state, out, cap));
        e.kept = true;
        r as u64
        }
    })?;
    l.func_wrap("zgx", "zgx_state_str_sub", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u64, p3: u32, p4: u64| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let from = p1 as usize;
        let to = p2 as usize;
        let cap = p4 as usize;
        let state = e.handle(p0);
        let out = e.ptr(p3);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_str_sub(state, from, to, out, cap));
        e.kept = true;
        r as u64
        }
    })?;
    l.func_wrap("zgx", "zgx_state_str_find", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32, p4: u64, p5: u32, p6: u64, p7: u32| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let match_case = p3 != 0;
        let limit = p4 as usize;
        let cap = p6 as usize;
        let state = e.handle(p0);
        let query = e.ptr(p1);
        let out = e.ptr(p5);
        let more = e.ptr(p7);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_state_str_find(state, query, len, match_case, limit, out, cap, more));
        e.kept = true;
        r as u64
        }
    })?;
    l.func_wrap("zgx", "zgx_frames_begin", |mut caller: Caller<'_, Guest>, p0: f64, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let window_ms = p0 as f64;
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let done = if p1 == 0 { ptr::null_mut() } else { t_zgx_frames_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_frames_begin(window_ms, done, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_frames_finish", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let measure = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_frames_finish(measure));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_frames_free", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let measure = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_frames_free(measure));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_use_context", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let name = e.ptr(p0);
        let out = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_use_context(name, len, out));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_persist_storage", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let app_id_len = p1 as usize;
        let dir_len = p3 as usize;
        let app_id = e.ptr(p0);
        let dir = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_persist_storage(app_id, app_id_len, dir, dir_len));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_persist_int", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let initial = p3 as i64;
        let runtime = e.handle(p0);
        let key_ = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_persist_int(runtime, key_, len, initial));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_persist_num", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: f64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let initial = p3 as f64;
        let runtime = e.handle(p0);
        let key_ = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_persist_num(runtime, key_, len, initial));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_persist_bool", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let initial = p3 != 0;
        let runtime = e.handle(p0);
        let key_ = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_persist_bool(runtime, key_, len, initial));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_persist_str", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32, p4: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let initial_len = p4 as usize;
        let runtime = e.handle(p0);
        let key_ = e.ptr(p1);
        let initial = e.ptr(p3);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_persist_str(runtime, key_, len, initial, initial_len));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_persist_save", |mut caller: Caller<'_, Guest>, | {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_persist_save());
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_holds", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let r_ = e.handle(p0);
        let other = e.handle(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_holds(r_, other));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_editing", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let r_ = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_editing(r_));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_assistive", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let r_ = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_assistive(r_));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_refresh_ms", |mut caller: Caller<'_, Guest>, p0: u32| -> f64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let r_ = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_refresh_ms(r_));
        e.kept = true;
        r
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_pointer", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let r_ = e.handle(p0);
        let out = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_pointer(r_, out));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_layout_bounds", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let r_ = e.handle(p0);
        let out = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_layout_bounds(r_, out));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_text_geometry", |mut caller: Caller<'_, Guest>, p0: u32| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let r_ = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_text_geometry(r_));
        e.kept = true;
        r as u64
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_after_layout", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let r_ = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_callback::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_after_layout(r_, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_ref_on_layout", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let r_ = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_callback::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_ref_on_layout(r_, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_untracked", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let runtime = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_callback::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_untracked(runtime, f_, data, user));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_settle", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let runtime = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_settle(runtime));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_load_font", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32, p4: u32, p5: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let bytes = e.ptr(p0);
        let calls0 = Calls::shared(e.plugin(), [p2, p3, 0, 0, 0, 0, 0, 0], p4, p5);
        let family = if p2 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let why = if p3 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<1> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_load_font(bytes, len, family, why, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_replace_font", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32, p4: u32, p5: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let bytes = e.ptr(p0);
        let calls0 = Calls::shared(e.plugin(), [p2, p3, 0, 0, 0, 0, 0, 0], p4, p5);
        let family = if p2 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let why = if p3 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<1> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_replace_font(bytes, len, family, why, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_fade_now", |mut caller: Caller<'_, Guest>, | -> f64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_fade_now());
        e.kept = true;
        r
        }
    })?;
    l.func_wrap("zgx", "zgx_number", |mut caller: Caller<'_, Guest>, p0: f64, p1: u32, p2: u32, p3: u32, p4: u32, p5: u64, p6: u32, p7: u32, p8: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let n_ = p0 as f64;
        let decimals = p1 as i32;
        let flags = p2 as u32;
        let sign = p3 as u32;
        let currency_len = p5 as usize;
        let currency = e.ptr(p4);
        let calls0 = Calls::shared(e.plugin(), [p6, 0, 0, 0, 0, 0, 0, 0], p7, p8);
        let f_ = if p6 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_number(n_, decimals, flags, sign, currency, currency_len, f_, data, user));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_shortcut_text", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32, p4: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let keys = e.ptr(p0);
        let calls0 = Calls::shared(e.plugin(), [p2, 0, 0, 0, 0, 0, 0, 0], p3, p4);
        let f_ = if p2 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_shortcut_text(keys, len, f_, data, user));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_i18n_load", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32, p4: u64, p5: u32, p6: u32, p7: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let dir_len = p2 as usize;
        let source_len = p4 as usize;
        let runtime = e.handle(p0);
        let dir = e.ptr(p1);
        let source = e.ptr(p3);
        let calls0 = Calls::shared(e.plugin(), [p5, 0, 0, 0, 0, 0, 0, 0], p6, p7);
        let why = if p5 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_i18n_load(runtime, dir, dir_len, source, source_len, why, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_t", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32, p4: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let key_len = p2 as usize;
        let len = p4 as usize;
        let runtime = e.handle(p0);
        let key_ = e.ptr(p1);
        let args_ = e.array(p3, len as usize, 40, |e, at| g_zgx_message_arg(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_t(runtime, key_, key_len, args_, len));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_message_key", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let state = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_message_key(state, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_locale_set", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let locale = e.ptr(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_locale_set(locale, len));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_locale_get", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let tracked = p0 != 0;
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_locale_get(tracked, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_locale_current", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let calls0 = Calls::shared(e.plugin(), [p0, 0, 0, 0, 0, 0, 0, 0], p1, p2);
        let f_ = if p0 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_locale_current(f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_locale_direction", |mut caller: Caller<'_, Guest>, | -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_locale_direction());
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_locales", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let calls0 = Calls::shared(e.plugin(), [p0, 0, 0, 0, 0, 0, 0, 0], p1, p2);
        let f_ = if p0 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_locales(f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_markdown_view_on", |mut caller: Caller<'_, Guest>, | {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_markdown_view_on());
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_markdown", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32, p4: u32, p5: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let flags = p2 as u32;
        let text = e.ptr(p0);
        let calls0 = Calls::shared(e.plugin(), [p3, 0, 0, 0, 0, 0, 0, 0], p4, p5);
        let f_ = if p3 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_markdown(text, len, flags, f_, data, user));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_markdown_parser_new", |mut caller: Caller<'_, Guest>, p0: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let flags = p0 as u32;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_markdown_parser_new(flags));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_markdown_parser_set", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32, p4: u32, p5: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let parser = e.handle(p0);
        let text = e.ptr(p1);
        let calls0 = Calls::shared(e.plugin(), [p3, 0, 0, 0, 0, 0, 0, 0], p4, p5);
        let f_ = if p3 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_markdown_parser_set(parser, text, len, f_, data, user));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_markdown_parser_set_lazy", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u64, p4: u32, p5: u32, p6: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let threshold = p3 as usize;
        let parser = e.handle(p0);
        let text = e.ptr(p1);
        let calls0 = Calls::shared(e.plugin(), [p4, 0, 0, 0, 0, 0, 0, 0], p5, p6);
        let f_ = if p4 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_markdown_parser_set_lazy(parser, text, len, threshold, f_, data, user));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_markdown_parser_step", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u64, p3: u32, p4: u32, p5: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let budget = p1 as usize;
        let first = p2 as i64;
        let parser = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p3, 0, 0, 0, 0, 0, 0, 0], p4, p5);
        let f_ = if p3 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_markdown_parser_step(parser, budget, first, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_markdown_parser_free", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let parser = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_markdown_parser_free(parser));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_headless_copy", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u64, p3: u32, p4: u32, p5: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p2 as usize;
        let headless = e.handle(p0);
        let text = e.ptr(p1);
        let calls0 = Calls::shared(e.plugin(), [p3, 0, 0, 0, 0, 0, 0, 0], p4, p5);
        let f_ = if p3 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_headless_copy(headless, text, len, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_window_main", |mut caller: Caller<'_, Guest>, | -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_window_main());
        e.kept = true;
        r as u64
        }
    })?;
    l.func_wrap("zgx", "zgx_window_open_now", |mut caller: Caller<'_, Guest>, p0: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let window = p0 as u64;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_window_open_now(window));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_window_bool", |mut caller: Caller<'_, Guest>, p0: u64, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let window = p0 as u64;
        let which = p1 as u32;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_window_bool(window, which));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_window_num", |mut caller: Caller<'_, Guest>, p0: u64, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let window = p0 as u64;
        let which = p1 as u32;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_window_num(window, which));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_window_rect", |mut caller: Caller<'_, Guest>, p0: u64, p1: u32, p2: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let window = p0 as u64;
        let which = p1 as u32;
        let out = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_window_rect(window, which, out));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_window_transition", |mut caller: Caller<'_, Guest>, p0: u64, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let window = p0 as u64;
        let duration = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_window_transition(window, duration));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_window_popups", |mut caller: Caller<'_, Guest>, p0: u64, p1: u32, p2: u64| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let window = p0 as u64;
        let cap = p2 as usize;
        let out = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_window_popups(window, out, cap));
        e.kept = true;
        r as u64
        }
    })?;
    l.func_wrap("zgx", "zgx_window_info_get", |mut caller: Caller<'_, Guest>, p0: u64, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let window = p0 as u64;
        let out = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_window_info_get(window, out));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_window_last_error", |mut caller: Caller<'_, Guest>, p0: u64, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let window = p0 as u64;
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_window_last_error(window, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_window_displays", |mut caller: Caller<'_, Guest>, p0: u64, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let window = p0 as u64;
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_displays_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_window_displays(window, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_window_hold_frames", |mut caller: Caller<'_, Guest>, p0: u64, p1: f64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let window = p0 as u64;
        let ms = p1 as f64;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_window_hold_frames(window, ms));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_window_find", |mut caller: Caller<'_, Guest>, p0: u64, p1: u32, p2: u32, p3: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let window = p0 as u64;
        let op = p1 as u32;
        let len = p3 as usize;
        let query = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_window_find(window, op, query, len));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_window_find_status", |mut caller: Caller<'_, Guest>, p0: u64, p1: u32, p2: u32, p3: u32, p4: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let window = p0 as u64;
        let out = e.ptr(p1);
        let calls0 = Calls::shared(e.plugin(), [p2, 0, 0, 0, 0, 0, 0, 0], p3, p4);
        let f_ = if p2 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_window_find_status(window, out, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_window_selected_text", |mut caller: Caller<'_, Guest>, p0: u64, p1: u32, p2: u32, p3: u32, p4: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let window = p0 as u64;
        let html = p1 != 0;
        let calls0 = Calls::shared(e.plugin(), [p2, 0, 0, 0, 0, 0, 0, 0], p3, p4);
        let f_ = if p2 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_window_selected_text(window, html, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_window_selection", |mut caller: Caller<'_, Guest>, p0: u64, p1: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let window = p0 as u64;
        let look_up = p1 != 0;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_window_selection(window, look_up));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_window_set_flag", |mut caller: Caller<'_, Guest>, p0: u64, p1: u32, p2: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let window = p0 as u64;
        let which = p1 as u32;
        let on = p2 != 0;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_window_set_flag(window, which, on));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_window_set_size", |mut caller: Caller<'_, Guest>, p0: u64, p1: u32, p2: f64, p3: f64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let window = p0 as u64;
        let which = p1 as u32;
        let width = p2 as f64;
        let height = p3 as f64;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_window_set_size(window, which, width, height));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_window_set_bounds", |mut caller: Caller<'_, Guest>, p0: u64, p1: u32, p2: u32, p3: u32, p4: u32, p5: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let window = p0 as u64;
        let x = p1 as i32;
        let y = p2 as i32;
        let width = p3 as u32;
        let height = p4 as u32;
        let placed = p5 != 0;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_window_set_bounds(window, x, y, width, height, placed));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_window_set_title", |mut caller: Caller<'_, Guest>, p0: u64, p1: u32, p2: u64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let window = p0 as u64;
        let len = p2 as usize;
        let at_ = e.ptr(p1);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_window_set_title(window, at_, len));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_window_set_glass", |mut caller: Caller<'_, Guest>, p0: u64, p1: u32, p2: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let window = p0 as u64;
        let glass = p1 as u32;
        let plain = p2 != 0;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_window_set_glass(window, glass, plain));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_window_set_appearance", |mut caller: Caller<'_, Guest>, p0: u64, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let window = p0 as u64;
        let appearance = p1 as u32;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_window_set_appearance(window, appearance));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_window_set_frame_rate", |mut caller: Caller<'_, Guest>, p0: u64, p1: f64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let window = p0 as u64;
        let hz = p1 as f64;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_window_set_frame_rate(window, hz));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_window_do", |mut caller: Caller<'_, Guest>, p0: u64, p1: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let window = p0 as u64;
        let what = p1 as u32;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_window_do(window, what));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_window_open", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let options = e.array(p0, 1, 184, |e, at| g_zgx_window_options(e, at));
        let calls0 = Calls::make(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3, p4);
        let build = if p1 == 0 { ptr::null_mut() } else { t_zgx_window_build::<0> as *mut c_void };
        let free = free_calls as *mut c_void;
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_window_open(options, build, data, user, free));
        e.kept = true;
        r as u64
        }
    })?;
    l.func_wrap("zgx", "zgx_window_declare", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32, p5: u32| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let open = e.handle(p0);
        let options = e.array(p1, 1, 184, |e, at| g_zgx_window_options(e, at));
        let calls0 = Calls::make(e.plugin(), [p2, 0, 0, 0, 0, 0, 0, 0], p3, p4, p5);
        let build = if p2 == 0 { ptr::null_mut() } else { t_zgx_window_build::<0> as *mut c_void };
        let free = free_calls as *mut c_void;
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_window_declare(open, options, build, data, user, free));
        e.kept = true;
        r as u64
        }
    })?;
    l.func_wrap("zgx", "zgx_window_forget", |mut caller: Caller<'_, Guest>, p0: u64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let declared = p0 as u64;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_window_forget(declared));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_windows_follow", |mut caller: Caller<'_, Guest>, p0: u32| -> u64 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let items = e.array(p0, 1, 32, |e, at| g_zgx_item_windows(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_windows_follow(items));
        e.kept = true;
        r as u64
        }
    })?;
    l.func_wrap("zgx", "zgx_on_menu_action", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let calls0 = Calls::shared(e.plugin(), [p0, 0, 0, 0, 0, 0, 0, 0], p1, p2);
        let f_ = if p0 == 0 { ptr::null_mut() } else { t_zgx_menu_action_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_on_menu_action(f_, data, user));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_set_menus", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32, p4: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let menus = e.array(p0, len as usize, 32, |e, at| g_zgx_menu(e, at));
        let calls0 = Calls::shared(e.plugin(), [p2, 0, 0, 0, 0, 0, 0, 0], p3, p4);
        let error = if p2 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_set_menus(menus, len, error, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_set_menu_state", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let enabled = p2 as u32;
        let checked = p3 as u32;
        let action = e.ptr(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_set_menu_state(action, len, enabled, checked));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_has_native_app_menu", |mut caller: Caller<'_, Guest>, | -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_has_native_app_menu());
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_window_context_menu", |mut caller: Caller<'_, Guest>, p0: u64, p1: u32, p2: f64, p3: f64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let window = p0 as u64;
        let x = p2 as f64;
        let y = p3 as f64;
        let menu = e.array(p1, 1, 32, |e, at| g_zgx_menu(e, at));
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_window_context_menu(window, menu, x, y));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_window_on_close_request", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let calls0 = Calls::make(e.plugin(), [p0, 0, 0, 0, 0, 0, 0, 0], p1, p2, p3);
        let f_ = if p0 == 0 { ptr::null_mut() } else { t_zgx_close_fn::<0> as *mut c_void };
        let free = free_calls as *mut c_void;
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_window_on_close_request(f_, data, user, free));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_window_on_closed", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let calls0 = Calls::make(e.plugin(), [p0, 0, 0, 0, 0, 0, 0, 0], p1, p2, p3);
        let f_ = if p0 == 0 { ptr::null_mut() } else { t_zgx_callback::<0> as *mut c_void };
        let free = free_calls as *mut c_void;
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_window_on_closed(f_, data, user, free));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_command_add", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32, p4: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let command = e.array(p0, 1, 72, |e, at| g_zgx_app_command(e, at));
        let calls0 = Calls::make(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3, p4);
        let run = if p1 == 0 { ptr::null_mut() } else { t_zgx_callback::<0> as *mut c_void };
        let free = free_calls as *mut c_void;
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_command_add(command, run, data, user, free));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_command_remove", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let id = e.ptr(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_command_remove(id, len));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_command_run", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let id = e.ptr(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_command_run(id, len));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_shortcut_owner", |mut caller: Caller<'_, Guest>, p0: u32, p1: u64, p2: u32, p3: u32, p4: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let len = p1 as usize;
        let keys = e.ptr(p0);
        let calls0 = Calls::shared(e.plugin(), [p2, 0, 0, 0, 0, 0, 0, 0], p3, p4);
        let f_ = if p2 == 0 { ptr::null_mut() } else { t_zgx_text_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_shortcut_owner(keys, len, f_, data, user));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_prompt", |mut caller: Caller<'_, Guest>, p0: u64, p1: u32, p2: u32, p3: u32, p4: u32, p5: u32, p6: u32, p7: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let window = p0 as u64;
        let level = p3 as u32;
        let buttons = p4 as u32;
        let title = g_zgx_str(&mut e, p1);
        let description = g_zgx_str(&mut e, p2);
        let calls0 = Calls::shared(e.plugin(), [p5, 0, 0, 0, 0, 0, 0, 0], p6, p7);
        let done = if p5 == 0 { ptr::null_mut() } else { t_zgx_prompt_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_prompt(window, title, description, level, buttons, done, data, user));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_app_run_with", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let options = e.array(p0, 1, 232, |e, at| g_zgx_app_options(e, at));
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, 0);
        let setup = if p1 == 0 { ptr::null_mut() } else { t_zgx_setup::<0> as *mut c_void };
        let data = calls0;
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_app_run_with(options, setup, data));
        e.kept = true;
        r as u32
        }
    })?;
    l.func_wrap("zgx", "zgx_app_quit", |mut caller: Caller<'_, Guest>, | {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_app_quit());
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_release_thread_heap", |mut caller: Caller<'_, Guest>, | {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_release_thread_heap());
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_issue_report", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u64| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let kind = p1 as u32;
        let len = p3 as usize;
        let runtime = e.handle(p0);
        let at_ = e.ptr(p2);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_issue_report(runtime, kind, at_, len));
        e.kept = true;
        }
    })?;
    l.func_wrap("zgx", "zgx_issue_listen", |mut caller: Caller<'_, Guest>, p0: u32, p1: u32, p2: u32, p3: u32| -> u32 {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let runtime = e.handle(p0);
        let calls0 = Calls::shared(e.plugin(), [p1, 0, 0, 0, 0, 0, 0, 0], p2, p3);
        let f_ = if p1 == 0 { ptr::null_mut() } else { t_zgx_issue_fn::<0> as *mut c_void };
        let data = calls0;
        let user: *mut c_void = ptr::null_mut();
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_issue_listen(runtime, f_, data, user));
        e.kept = true;
        e.hold(r as *const c_void)
        }
    })?;
    l.func_wrap("zgx", "zgx_issue_listener_release", |mut caller: Caller<'_, Guest>, p0: u32| {
        let inside = Inside::of(&mut caller);
        let mut e = Edge::new(caller.as_context_mut());
        unsafe {
        let listener = e.handle(p0);
        #[allow(clippy::let_unit_value)]
        let r = inside.run(|| ffi::zgx_issue_listener_release(listener));
        e.kept = true;
        }
    })?;
    Ok(())
}

pub(super) fn resolve(kind: &[u8]) -> *const c_void {
    match kind {
        b"native_RowFn" => t_rs_native_RowFn::<PACKED> as *const c_void,
        b"native_KeysFn" => t_rs_native_KeysFn::<PACKED> as *const c_void,
        b"native_KeyedRowFn" => t_rs_native_KeyedRowFn::<PACKED> as *const c_void,
        b"native_Callback" => t_rs_native_Callback::<PACKED> as *const c_void,
        b"native_SubmitFn" => t_rs_native_SubmitFn::<PACKED> as *const c_void,
        b"native_StyleFn" => t_rs_native_StyleFn::<PACKED> as *const c_void,
        b"anim_anime_ClipFn" => t_rs_anim_anime_ClipFn::<PACKED> as *const c_void,
        b"anim_anime_NumFn" => t_rs_anim_anime_NumFn::<PACKED> as *const c_void,
        b"anim_anime_TargetFn" => t_rs_anim_anime_TargetFn::<PACKED> as *const c_void,
        b"anim_anime_ScopeFn" => t_rs_anim_anime_ScopeFn::<PACKED> as *const c_void,
        b"components_TreeChildrenFn" => t_rs_components_TreeChildrenFn::<PACKED> as *const c_void,
        b"components_CellFn" => t_rs_components_CellFn::<PACKED> as *const c_void,
        b"components_EditFn" => t_rs_components_EditFn::<PACKED> as *const c_void,
        b"components_RowFn" => t_rs_components_RowFn::<PACKED> as *const c_void,
        b"components_ColumnsFn" => t_rs_components_ColumnsFn::<PACKED> as *const c_void,
        b"components_DayFn" => t_rs_components_DayFn::<PACKED> as *const c_void,
        b"components_TextFn" => t_rs_components_TextFn::<PACKED> as *const c_void,
        b"containers_HeightsFn" => t_rs_containers_HeightsFn::<PACKED> as *const c_void,
        b"containers_StickyFn" => t_rs_containers_StickyFn::<PACKED> as *const c_void,
        b"containers_EstimateFn" => t_rs_containers_EstimateFn::<PACKED> as *const c_void,
        b"containers_ThemeFn" => t_rs_containers_ThemeFn::<PACKED> as *const c_void,
        b"containers_CaseTextFn" => t_rs_containers_CaseTextFn::<PACKED> as *const c_void,
        b"controls_SelectFn" => t_rs_controls_SelectFn::<PACKED> as *const c_void,
        b"controls_ChangedFn" => t_rs_controls_ChangedFn::<PACKED> as *const c_void,
        b"controls_TabLabelFn" => t_rs_controls_TabLabelFn::<PACKED> as *const c_void,
        b"controls_MovedFn" => t_rs_controls_MovedFn::<PACKED> as *const c_void,
        b"controls_ItemsFn" => t_rs_controls_ItemsFn::<PACKED> as *const c_void,
        b"editing_HighlightFn" => t_rs_editing_HighlightFn::<PACKED> as *const c_void,
        b"editing_RangesFn" => t_rs_editing_RangesFn::<PACKED> as *const c_void,
        b"editing_LineInsetFn" => t_rs_editing_LineInsetFn::<PACKED> as *const c_void,
        b"editing_LineMarksFn" => t_rs_editing_LineMarksFn::<PACKED> as *const c_void,
        b"editing_AtomsFn" => t_rs_editing_AtomsFn::<PACKED> as *const c_void,
        b"editing_AtomsToldFn" => t_rs_editing_AtomsToldFn::<PACKED> as *const c_void,
        b"editing_AtomPressFn" => t_rs_editing_AtomPressFn::<PACKED> as *const c_void,
        b"editing_AtomHoverFn" => t_rs_editing_AtomHoverFn::<PACKED> as *const c_void,
        b"editing_CaretFn" => t_rs_editing_CaretFn::<PACKED> as *const c_void,
        b"editing_TopLineFn" => t_rs_editing_TopLineFn::<PACKED> as *const c_void,
        b"embed_SceneVecFn" => t_rs_embed_SceneVecFn::<PACKED> as *const c_void,
        b"embed_SceneHitFn" => t_rs_embed_SceneHitFn::<PACKED> as *const c_void,
        b"embed_SceneHoverFn" => t_rs_embed_SceneHoverFn::<PACKED> as *const c_void,
        b"events_DragFn" => t_rs_events_DragFn::<PACKED> as *const c_void,
        b"events_PayloadFn" => t_rs_events_PayloadFn::<PACKED> as *const c_void,
        b"events_FilesFn" => t_rs_events_FilesFn::<PACKED> as *const c_void,
        b"events_ExportFn" => t_rs_events_ExportFn::<PACKED> as *const c_void,
        b"events_ActionFn" => t_rs_events_ActionFn::<PACKED> as *const c_void,
        b"events_CopyFn" => t_rs_events_CopyFn::<PACKED> as *const c_void,
        b"events_PasteFn" => t_rs_events_PasteFn::<PACKED> as *const c_void,
        b"events_EventFn" => t_rs_events_EventFn::<PACKED> as *const c_void,
        b"media_FxFn" => t_rs_media_FxFn::<PACKED> as *const c_void,
        b"media_SizeFn" => t_rs_media_SizeFn::<PACKED> as *const c_void,
        b"media_BitmapFn" => t_rs_media_BitmapFn::<PACKED> as *const c_void,
        b"media_DrawFn" => t_rs_media_DrawFn::<PACKED> as *const c_void,
        b"media_ItemDrawFn" => t_rs_media_ItemDrawFn::<PACKED> as *const c_void,
        b"media_ViewFn" => t_rs_media_ViewFn::<PACKED> as *const c_void,
        b"media_ParamsFn" => t_rs_media_ParamsFn::<PACKED> as *const c_void,
        b"overlays_SpanMenuFn" => t_rs_overlays_SpanMenuFn::<PACKED> as *const c_void,
        b"reactive_FramesFn" => t_rs_reactive_FramesFn::<PACKED> as *const c_void,
        b"text_LinkOpenFn" => t_rs_text_LinkOpenFn::<PACKED> as *const c_void,
        b"text_SelectionCopyFn" => t_rs_text_SelectionCopyFn::<PACKED> as *const c_void,
        b"text_RowTextFn" => t_rs_text_RowTextFn::<PACKED> as *const c_void,
        _ => ptr::null(),
    }
}
