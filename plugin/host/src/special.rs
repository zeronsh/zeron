use std::ffi::c_void;

use super::imports::*;
use super::{Calls, Edge, RESOLVED_BY_THE_PLUGIN, packed};

fn is_state(tag: u8) -> bool {
    matches!(
        tag,
        TAG_STATE_INT
            | TAG_STATE_NUM
            | TAG_STATE_F32
            | TAG_STATE_BOOL
            | TAG_STATE_STR
            | TAG_STATE_TEXT
    )
}

enum MapEnd {
    FromStart = 0,
    FromEnd = 1,
    ToStart = 2,
    ToEnd = 3,
}

const MAP_WORD_FIRST_END_IS_STATE_BIT: u32 = 17;

fn map_end_is_state(word: u32, end: MapEnd) -> bool {
    word & 1 << (MAP_WORD_FIRST_END_IS_STATE_BIT + end as u32) != 0
}

pub(super) unsafe fn g_zgx_prop(e: &mut Edge, at: u32) -> H_zgx_prop {
    // SAFETY: the caller's: `at` holds a property in the plugin's memory.
    let mut p: H_zgx_prop = unsafe { e.rd(at) };
    let (a, b, c) = (p.a as u32, p.b as u32, p.c as u32);
    let handle = |e: &Edge, w: u32| e.handle(w) as u64;
    match p.prop {
        EXTRA_VARIANT
        | EXTRA_SCROLLBAR_STYLE
        | EXTRA_SWITCH_KEEP_FOCUS
        | EXTRA_EACH_LIST
        | EXTRA_TABS_ITEMS
        | EXTRA_REF
        | EXTRA_MASK
        | EXTRA_BG_SHADER
        | EXTRA_LAYER_SHADER
        | EXTRA_GPU_VIEW
        | EXTRA_TERM
        | EXTRA_WEB
        | EXTRA_SCENE
        | EXTRA_SURFACE
            if p.tag != TAG_STATE_INT =>
        {
            p.a = handle(e, a)
        }
        EXTRA_THEME | EXTRA_FX | EXTRA_SRC
            if !matches!(p.tag, TAG_FN | TAG_STR | TAG_STATE_STR) =>
        {
            p.a = handle(e, a)
        }
        EXTRA_KEYMAP => {
            let (size, n) = (S_zgx_key_binding, p.b as usize);
            // SAFETY: a key binding each, as the property says.
            p.a = e.array(a, n, size, |e, at| unsafe { g_zgx_key_binding(e, at) }) as u64
        }
        EXTRA_FIELD => {
            // SAFETY: a form field, as the property says.
            let field = unsafe { g_zgx_form_field(e, a) };
            p.a = if a == 0 { 0 } else { e.keep(field) as u64 }
        }
        EXTRA_GRID_COLUMNS => {
            let n = p.b as usize;
            // SAFETY: a grid column each, as the property says.
            p.a = e.array(a, n, S_zgx_grid_column, |e, at| unsafe {
                g_zgx_grid_column(e, at)
            }) as u64
        }
        EXTRA_COMMANDS => {
            let n = p.b as usize;
            // SAFETY: a palette command each, as the property says.
            p.a = e.array(a, n, S_zgx_palette_command, |e, at| unsafe {
                g_zgx_palette_command(e, at)
            }) as u64
        }
        EXTRA_PROVIDE => p.b = e.ptr(b) as u64,
        EXTRA_MAP => {
            p.a = handle(e, a);
            if map_end_is_state(p.word, MapEnd::FromStart) {
                p.b = handle(e, b);
            }
            if map_end_is_state(p.word, MapEnd::FromEnd) {
                p.c = handle(e, c);
            }
            e.cx.data_mut().map_word = p.word;
        }
        EXTRA_MAP_TO => {
            let word = e.cx.data().map_word;
            if map_end_is_state(word, MapEnd::ToStart) {
                p.a = handle(e, a);
            }
            if map_end_is_state(word, MapEnd::ToEnd) {
                p.b = handle(e, b);
            }
        }
        EXTRA_ANIM => {
            if is_state(p.tag) {
                p.a = handle(e, a);
            }
            p.b = handle(e, b);
        }
        // SAFETY: the caller's.
        _ => unsafe { by_tag(e, &mut p, a, b, c) },
    }
    p
}

unsafe fn by_tag(e: &mut Edge, p: &mut H_zgx_prop, a: u32, b: u32, c: u32) {
    match p.tag {
        TAG_STR => p.a = e.ptr(a) as u64,
        t if is_state(t) => p.a = e.handle(a) as u64,
        TAG_FN if p.a == ZGX_FN_RESOLVED => {
            (p.a, p.b, p.c) = packed(e.index(), RESOLVED_BY_THE_PLUGIN, b, c)
        }
        TAG_FN if a != 0 => (p.a, p.b, p.c) = packed(e.index(), a, b, c),
        TAG_GRADIENT | TAG_SHADOWS => p.a = e.ptr(a) as u64,
        TAG_RADIAL => {
            p.a = e.ptr(a) as u64;
            p.c = e.ptr(c) as u64;
        }
        TAG_LAYERS => {
            let n = p.b as usize;
            // SAFETY: a background layer each, as the property says.
            p.a = e.array(a, n, S_rs_RawBackgroundLayer, |e, at| unsafe {
                g_rs_RawBackgroundLayer(e, at)
            }) as u64
        }
        _ => {}
    }
}

pub(super) unsafe fn h_zgx_prop(e: &mut Edge, v: &H_zgx_prop, at: u32) {
    let mut p = *v;
    match p.tag {
        TAG_STR => p.a = e.out(p.a as usize as *const c_void, p.b as usize, 1) as u64,
        t if is_state(t) => p.a = e.hold(p.a as usize as *const c_void) as u64,
        TAG_NUM | TAG_PERCENT | TAG_COLOR | TAG_TOKEN | TAG_BOOL | TAG_WORD | TAG_INDEX
        | TAG_PAIR | TAG_CORNERS => {}
        _ => (p.a, p.b, p.c) = (0, 0, 0),
    }
    // SAFETY: the caller's: `at` has room for a property in the plugin's memory.
    unsafe { e.wr(at, p) }
}

pub(super) unsafe fn g_zgx_anime_value(e: &mut Edge, at: u32) -> H_zgx_anime_value {
    let o = O_zgx_anime_value;
    // SAFETY: the caller's: `at` holds an animation's value in the plugin's memory.
    unsafe {
        let (tag, num, text, len, ptr, data, user) = (
            e.rd::<u32>(at + o[0]),
            e.rd::<f64>(at + o[1]),
            e.rd::<u32>(at + o[2]),
            e.rd::<u64>(at + o[3]),
            e.rd::<u32>(at + o[4]),
            e.rd::<u32>(at + o[5]),
            e.rd::<u32>(at + o[6]),
        );
        let mut v = H_zgx_anime_value {
            tag,
            num,
            text: e.ptr(text),
            len: len as usize,
            ptr: std::ptr::null_mut(),
            data: std::ptr::null_mut(),
            user: std::ptr::null_mut(),
        };
        let called_back: Option<*mut c_void> = match tag {
            ZGX_ANIME_CALLBACK => Some(t_zgx_anime_clip_fn::<0> as *mut c_void),
            ZGX_ANIME_NUM_FN => Some(t_zgx_anime_num_fn::<0> as *mut c_void),
            ZGX_ANIME_TARGET_FN => Some(t_zgx_anime_target_fn::<0> as *mut c_void),
            ZGX_ANIME_DRAG_FN => Some(t_zgx_draggable_fn::<0> as *mut c_void),
            _ => None,
        };
        match called_back {
            Some(f) if ptr != 0 => {
                v.ptr = f;
                v.data = Calls::shared(e.plugin(), [ptr, 0, 0, 0, 0, 0, 0, 0], data, user);
            }
            Some(_) => {}
            None => v.ptr = e.handle(ptr),
        }
        v
    }
}

pub(super) unsafe fn g_zgx_message_arg(e: &mut Edge, at: u32) -> H_zgx_message_arg {
    let o = O_zgx_message_arg;
    // SAFETY: the caller's: `at` holds a message's argument in the plugin's memory.
    unsafe {
        let name = g_zgx_str(e, at + o[0]);
        let tag = e.rd::<u8>(at + o[1]);
        let (a, b) = (e.rd::<u64>(at + o[2]), e.rd::<u64>(at + o[3]));
        let a = match tag {
            TAG_STR => e.ptr(a as u32) as u64,
            t if is_state(t) => e.handle(a as u32) as u64,
            _ => a,
        };
        H_zgx_message_arg { name, tag, a, b }
    }
}
