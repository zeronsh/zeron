#+build freestanding, js, wasi
package guest

@(private)
G_zgx_str :: struct {
	f0: rawptr,
	f1: uint,
}
#assert(size_of(G_zgx_str) == 16)

@(export, link_name = "zgx_guest_zgx_fn_resolve")
guest_zgx_fn_resolve :: proc "c" (f: rawptr, p0: rawptr) -> rawptr {
	return (cast(proc "c" (rawptr) -> rawptr)f)(p0)
}

@(export, link_name = "zgx_guest_rs_anim_anime_ClipFn")
guest_rs_anim_anime_ClipFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_rs_anim_anime_NumFn")
guest_rs_anim_anime_NumFn :: proc "c" (f: rawptr, p0: f64, p1: rawptr, p2: rawptr) -> f64 {
	return (cast(proc "c" (f64, rawptr, rawptr) -> f64)f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_rs_anim_anime_ScopeFn")
guest_rs_anim_anime_ScopeFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_rs_anim_anime_TargetFn")
guest_rs_anim_anime_TargetFn :: proc "c" (f: rawptr, p0: u32, p1: u32, p2: rawptr, p3: rawptr, p4: rawptr) {
	(cast(proc "c" (u32, u32, rawptr, rawptr, rawptr))f)(p0, p1, p2, p3, p4)
}

@(export, link_name = "zgx_guest_rs_components_CellFn")
guest_rs_components_CellFn :: proc "c" (f: rawptr, out: ^G_zgx_str, p0: rawptr, p1: rawptr, p2: u64, p3: rawptr, p4: uint) {
	out^ = (cast(proc "c" (rawptr, rawptr, u64, rawptr, uint) -> G_zgx_str)f)(p0, p1, p2, p3, p4)
}

@(export, link_name = "zgx_guest_rs_components_ColumnsFn")
guest_rs_components_ColumnsFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint) {
	(cast(proc "c" (rawptr, rawptr, rawptr, uint))f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_rs_components_DayFn")
guest_rs_components_DayFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint, p4: u32) -> bool {
	return (cast(proc "c" (rawptr, rawptr, rawptr, uint, u32) -> bool)f)(p0, p1, p2, p3, p4)
}

@(export, link_name = "zgx_guest_rs_components_EditFn")
guest_rs_components_EditFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64, p3: rawptr, p4: uint, p5: rawptr, p6: uint) {
	(cast(proc "c" (rawptr, rawptr, u64, rawptr, uint, rawptr, uint))f)(p0, p1, p2, p3, p4, p5, p6)
}

@(export, link_name = "zgx_guest_rs_components_RowFn")
guest_rs_components_RowFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64) {
	(cast(proc "c" (rawptr, rawptr, u64))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_rs_components_TextFn")
guest_rs_components_TextFn :: proc "c" (f: rawptr, out: ^G_zgx_str, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint) {
	out^ = (cast(proc "c" (rawptr, rawptr, rawptr, uint) -> G_zgx_str)f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_rs_components_TreeChildrenFn")
guest_rs_components_TreeChildrenFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint, p4: rawptr, p5: uint) -> i64 {
	return (cast(proc "c" (rawptr, rawptr, rawptr, uint, rawptr, uint) -> i64)f)(p0, p1, p2, p3, p4, p5)
}

@(export, link_name = "zgx_guest_rs_containers_CaseTextFn")
guest_rs_containers_CaseTextFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr, rawptr))f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_rs_containers_EstimateFn")
guest_rs_containers_EstimateFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64, p3: u64, p4: f32) -> f32 {
	return (cast(proc "c" (rawptr, rawptr, u64, u64, f32) -> f32)f)(p0, p1, p2, p3, p4)
}

@(export, link_name = "zgx_guest_rs_containers_HeightsFn")
guest_rs_containers_HeightsFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64, p3: rawptr) {
	(cast(proc "c" (rawptr, rawptr, u64, rawptr))f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_rs_containers_StickyFn")
guest_rs_containers_StickyFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64, p3: rawptr) {
	(cast(proc "c" (rawptr, rawptr, u64, rawptr))f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_rs_containers_ThemeFn")
guest_rs_containers_ThemeFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr) -> rawptr {
	return (cast(proc "c" (rawptr, rawptr) -> rawptr)f)(p0, p1)
}

@(export, link_name = "zgx_guest_rs_controls_ChangedFn")
guest_rs_controls_ChangedFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: f64, p3: ^G_zgx_str) {
	(cast(proc "c" (rawptr, rawptr, f64, G_zgx_str))f)(p0, p1, p2, p3^)
}

@(export, link_name = "zgx_guest_rs_controls_ItemsFn")
guest_rs_controls_ItemsFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_rs_controls_MovedFn")
guest_rs_controls_MovedFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64, p3: ^G_zgx_str) {
	(cast(proc "c" (rawptr, rawptr, u64, G_zgx_str))f)(p0, p1, p2, p3^)
}

@(export, link_name = "zgx_guest_rs_controls_SelectFn")
guest_rs_controls_SelectFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_rs_controls_TabLabelFn")
guest_rs_controls_TabLabelFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64, p3: rawptr) {
	(cast(proc "c" (rawptr, rawptr, u64, rawptr))f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_rs_editing_AtomHoverFn")
guest_rs_editing_AtomHoverFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: ^G_zgx_str, p4: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr, G_zgx_str, rawptr))f)(p0, p1, p2, p3^, p4)
}

@(export, link_name = "zgx_guest_rs_editing_AtomPressFn")
guest_rs_editing_AtomPressFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: ^G_zgx_str, p4: f32, p5: f32) -> bool {
	return (cast(proc "c" (rawptr, rawptr, rawptr, G_zgx_str, f32, f32) -> bool)f)(p0, p1, p2, p3^, p4, p5)
}

@(export, link_name = "zgx_guest_rs_editing_AtomsFn")
guest_rs_editing_AtomsFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: ^G_zgx_str, p3: rawptr, p4: uint, p5: rawptr, p6: rawptr) {
	(cast(proc "c" (rawptr, rawptr, G_zgx_str, rawptr, uint, rawptr, rawptr))f)(p0, p1, p2^, p3, p4, p5, p6)
}

@(export, link_name = "zgx_guest_rs_editing_AtomsToldFn")
guest_rs_editing_AtomsToldFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: ^G_zgx_str, p3: rawptr, p4: uint, p5: rawptr, p6: uint, p7: rawptr, p8: uint) {
	(cast(proc "c" (rawptr, rawptr, G_zgx_str, rawptr, uint, rawptr, uint, rawptr, uint))f)(p0, p1, p2^, p3, p4, p5, p6, p7, p8)
}

@(export, link_name = "zgx_guest_rs_editing_CaretFn")
guest_rs_editing_CaretFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64, p3: u64, p4: u64, p5: u64) {
	(cast(proc "c" (rawptr, rawptr, u64, u64, u64, u64))f)(p0, p1, p2, p3, p4, p5)
}

@(export, link_name = "zgx_guest_rs_editing_HighlightFn")
guest_rs_editing_HighlightFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: ^G_zgx_str, p3: u32, p4: rawptr, p5: rawptr) -> u32 {
	return (cast(proc "c" (rawptr, rawptr, G_zgx_str, u32, rawptr, rawptr) -> u32)f)(p0, p1, p2^, p3, p4, p5)
}

@(export, link_name = "zgx_guest_rs_editing_LineInsetFn")
guest_rs_editing_LineInsetFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64, p3: ^G_zgx_str, p4: u32, p5: rawptr) {
	(cast(proc "c" (rawptr, rawptr, u64, G_zgx_str, u32, rawptr))f)(p0, p1, p2, p3^, p4, p5)
}

@(export, link_name = "zgx_guest_rs_editing_LineMarksFn")
guest_rs_editing_LineMarksFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64, p3: ^G_zgx_str, p4: u32, p5: rawptr, p6: rawptr) {
	(cast(proc "c" (rawptr, rawptr, u64, G_zgx_str, u32, rawptr, rawptr))f)(p0, p1, p2, p3^, p4, p5, p6)
}

@(export, link_name = "zgx_guest_rs_editing_RangesFn")
guest_rs_editing_RangesFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr, rawptr))f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_rs_editing_TopLineFn")
guest_rs_editing_TopLineFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64) {
	(cast(proc "c" (rawptr, rawptr, u64))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_rs_embed_SceneHitFn")
guest_rs_embed_SceneHitFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64, p3: rawptr) {
	(cast(proc "c" (rawptr, rawptr, u64, rawptr))f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_rs_embed_SceneHoverFn")
guest_rs_embed_SceneHoverFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64) {
	(cast(proc "c" (rawptr, rawptr, u64))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_rs_embed_SceneVecFn")
guest_rs_embed_SceneVecFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_rs_events_ActionFn")
guest_rs_events_ActionFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64) -> bool {
	return (cast(proc "c" (rawptr, rawptr, u64) -> bool)f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_rs_events_CopyFn")
guest_rs_events_CopyFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint, p4: rawptr, p5: uint, p6: rawptr) -> bool {
	return (cast(proc "c" (rawptr, rawptr, rawptr, uint, rawptr, uint, rawptr) -> bool)f)(p0, p1, p2, p3, p4, p5, p6)
}

@(export, link_name = "zgx_guest_rs_events_DragFn")
guest_rs_events_DragFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) -> bool {
	return (cast(proc "c" (rawptr, rawptr, rawptr) -> bool)f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_rs_events_EventFn")
guest_rs_events_EventFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) -> bool {
	return (cast(proc "c" (rawptr, rawptr, rawptr) -> bool)f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_rs_events_ExportFn")
guest_rs_events_ExportFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64, p3: rawptr) {
	(cast(proc "c" (rawptr, rawptr, u64, rawptr))f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_rs_events_FilesFn")
guest_rs_events_FilesFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint, p4: rawptr) -> bool {
	return (cast(proc "c" (rawptr, rawptr, rawptr, uint, rawptr) -> bool)f)(p0, p1, p2, p3, p4)
}

@(export, link_name = "zgx_guest_rs_events_PasteFn")
guest_rs_events_PasteFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint, p4: bool) -> bool {
	return (cast(proc "c" (rawptr, rawptr, rawptr, uint, bool) -> bool)f)(p0, p1, p2, p3, p4)
}

@(export, link_name = "zgx_guest_rs_events_PayloadFn")
guest_rs_events_PayloadFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64, p3: rawptr) -> bool {
	return (cast(proc "c" (rawptr, rawptr, u64, rawptr) -> bool)f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_rs_media_BitmapFn")
guest_rs_media_BitmapFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr) -> rawptr {
	return (cast(proc "c" (rawptr, rawptr) -> rawptr)f)(p0, p1)
}

@(export, link_name = "zgx_guest_rs_media_DrawFn")
guest_rs_media_DrawFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: f32, p4: f32) {
	(cast(proc "c" (rawptr, rawptr, rawptr, f32, f32))f)(p0, p1, p2, p3, p4)
}

@(export, link_name = "zgx_guest_rs_media_FxFn")
guest_rs_media_FxFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr) -> rawptr {
	return (cast(proc "c" (rawptr, rawptr) -> rawptr)f)(p0, p1)
}

@(export, link_name = "zgx_guest_rs_media_ItemDrawFn")
guest_rs_media_ItemDrawFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: u64, p4: u64, p5: f32, p6: f32) {
	(cast(proc "c" (rawptr, rawptr, rawptr, u64, u64, f32, f32))f)(p0, p1, p2, p3, p4, p5, p6)
}

@(export, link_name = "zgx_guest_rs_media_ParamsFn")
guest_rs_media_ParamsFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_rs_media_SizeFn")
guest_rs_media_SizeFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: f32, p3: f32) {
	(cast(proc "c" (rawptr, rawptr, f32, f32))f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_rs_media_ViewFn")
guest_rs_media_ViewFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_rs_native_Callback")
guest_rs_native_Callback :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr) {
	(cast(proc "c" (rawptr, rawptr))f)(p0, p1)
}

@(export, link_name = "zgx_guest_rs_native_KeyedRowFn")
guest_rs_native_KeyedRowFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64, p3: u64, p4: rawptr, p5: rawptr) {
	(cast(proc "c" (rawptr, rawptr, u64, u64, rawptr, rawptr))f)(p0, p1, p2, p3, p4, p5)
}

@(export, link_name = "zgx_guest_rs_native_KeysFn")
guest_rs_native_KeysFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64, p3: rawptr) {
	(cast(proc "c" (rawptr, rawptr, u64, rawptr))f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_rs_native_RowFn")
guest_rs_native_RowFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64, p3: rawptr) {
	(cast(proc "c" (rawptr, rawptr, u64, rawptr))f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_rs_native_StyleFn")
guest_rs_native_StyleFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_rs_native_SubmitFn")
guest_rs_native_SubmitFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint) {
	(cast(proc "c" (rawptr, rawptr, rawptr, uint))f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_rs_overlays_SpanMenuFn")
guest_rs_overlays_SpanMenuFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: i64, p4: rawptr, p5: uint, p6: rawptr, p7: uint, p8: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr, i64, rawptr, uint, rawptr, uint, rawptr))f)(p0, p1, p2, p3, p4, p5, p6, p7, p8)
}

@(export, link_name = "zgx_guest_rs_reactive_FramesFn")
guest_rs_reactive_FramesFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_rs_text_LinkOpenFn")
guest_rs_text_LinkOpenFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: ^G_zgx_str) -> bool {
	return (cast(proc "c" (rawptr, rawptr, G_zgx_str) -> bool)f)(p0, p1, p2^)
}

@(export, link_name = "zgx_guest_rs_text_RowTextFn")
guest_rs_text_RowTextFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64, p3: rawptr) -> rawptr {
	return (cast(proc "c" (rawptr, rawptr, u64, rawptr) -> rawptr)f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_rs_text_SelectionCopyFn")
guest_rs_text_SelectionCopyFn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: rawptr) -> bool {
	return (cast(proc "c" (rawptr, rawptr, rawptr, rawptr) -> bool)f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_zgx_action_fn")
guest_zgx_action_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64) -> bool {
	return (cast(proc "c" (rawptr, rawptr, u64) -> bool)f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_alpha_fn")
guest_zgx_alpha_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u32, p3: u32) -> f32 {
	return (cast(proc "c" (rawptr, rawptr, u32, u32) -> f32)f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_zgx_anime_clip_fn")
guest_zgx_anime_clip_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_anime_num_fn")
guest_zgx_anime_num_fn :: proc "c" (f: rawptr, p0: f64, p1: rawptr, p2: rawptr) -> f64 {
	return (cast(proc "c" (f64, rawptr, rawptr) -> f64)f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_anime_target_fn")
guest_zgx_anime_target_fn :: proc "c" (f: rawptr, p0: u32, p1: u32, p2: rawptr, p3: rawptr, p4: rawptr) {
	(cast(proc "c" (u32, u32, rawptr, rawptr, rawptr))f)(p0, p1, p2, p3, p4)
}

@(export, link_name = "zgx_guest_zgx_app_event_fn")
guest_zgx_app_event_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u32, p3: rawptr, p4: uint) {
	(cast(proc "c" (rawptr, rawptr, u32, rawptr, uint))f)(p0, p1, p2, p3, p4)
}

@(export, link_name = "zgx_guest_zgx_atoms_fn")
guest_zgx_atoms_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint) {
	(cast(proc "c" (rawptr, rawptr, rawptr, uint))f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_zgx_audio_clip_fn")
guest_zgx_audio_clip_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_bitmap_fn")
guest_zgx_bitmap_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_build")
guest_zgx_build :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr) -> rawptr {
	return (cast(proc "c" (rawptr, rawptr) -> rawptr)f)(p0, p1)
}

@(export, link_name = "zgx_guest_zgx_callback")
guest_zgx_callback :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr) {
	(cast(proc "c" (rawptr, rawptr))f)(p0, p1)
}

@(export, link_name = "zgx_guest_zgx_cell_fn")
guest_zgx_cell_fn :: proc "c" (f: rawptr, out: ^G_zgx_str, p0: rawptr, p1: rawptr, p2: u64, p3: rawptr, p4: uint) {
	out^ = (cast(proc "c" (rawptr, rawptr, u64, rawptr, uint) -> G_zgx_str)f)(p0, p1, p2, p3, p4)
}

@(export, link_name = "zgx_guest_zgx_changed_fn")
guest_zgx_changed_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: f64, p3: ^G_zgx_str) {
	(cast(proc "c" (rawptr, rawptr, f64, G_zgx_str))f)(p0, p1, p2, p3^)
}

@(export, link_name = "zgx_guest_zgx_chunk_fn")
guest_zgx_chunk_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: ^G_zgx_str) {
	(cast(proc "c" (rawptr, rawptr, G_zgx_str))f)(p0, p1, p2^)
}

@(export, link_name = "zgx_guest_zgx_clipboard_read_fn")
guest_zgx_clipboard_read_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_close_fn")
guest_zgx_close_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr) -> bool {
	return (cast(proc "c" (rawptr, rawptr) -> bool)f)(p0, p1)
}

@(export, link_name = "zgx_guest_zgx_columns_fn")
guest_zgx_columns_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint) {
	(cast(proc "c" (rawptr, rawptr, rawptr, uint))f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_zgx_composition_fn")
guest_zgx_composition_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_compute_bool")
guest_zgx_compute_bool :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr) -> bool {
	return (cast(proc "c" (rawptr, rawptr) -> bool)f)(p0, p1)
}

@(export, link_name = "zgx_guest_zgx_compute_int")
guest_zgx_compute_int :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr) -> i64 {
	return (cast(proc "c" (rawptr, rawptr) -> i64)f)(p0, p1)
}

@(export, link_name = "zgx_guest_zgx_compute_num")
guest_zgx_compute_num :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr) -> f64 {
	return (cast(proc "c" (rawptr, rawptr) -> f64)f)(p0, p1)
}

@(export, link_name = "zgx_guest_zgx_compute_text")
guest_zgx_compute_text :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_copy_fn")
guest_zgx_copy_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint, p4: rawptr, p5: uint, p6: rawptr) -> bool {
	return (cast(proc "c" (rawptr, rawptr, rawptr, uint, rawptr, uint, rawptr) -> bool)f)(p0, p1, p2, p3, p4, p5, p6)
}

@(export, link_name = "zgx_guest_zgx_cue_fn")
guest_zgx_cue_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: f64, p3: f64, p4: rawptr, p5: uint) {
	(cast(proc "c" (rawptr, rawptr, f64, f64, rawptr, uint))f)(p0, p1, p2, p3, p4, p5)
}

@(export, link_name = "zgx_guest_zgx_day_fn")
guest_zgx_day_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint, p4: u32) -> bool {
	return (cast(proc "c" (rawptr, rawptr, rawptr, uint, u32) -> bool)f)(p0, p1, p2, p3, p4)
}

@(export, link_name = "zgx_guest_zgx_day_text_fn")
guest_zgx_day_text_fn :: proc "c" (f: rawptr, out: ^G_zgx_str, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint) {
	out^ = (cast(proc "c" (rawptr, rawptr, rawptr, uint) -> G_zgx_str)f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_zgx_displays_fn")
guest_zgx_displays_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint) {
	(cast(proc "c" (rawptr, rawptr, rawptr, uint))f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_zgx_done_fn")
guest_zgx_done_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: bool) {
	(cast(proc "c" (rawptr, rawptr, bool))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_download_fn")
guest_zgx_download_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: ^G_zgx_str, p4: ^G_zgx_str, p5: ^G_zgx_str) {
	(cast(proc "c" (rawptr, rawptr, rawptr, G_zgx_str, G_zgx_str, G_zgx_str))f)(p0, p1, p2, p3^, p4^, p5^)
}

@(export, link_name = "zgx_guest_zgx_download_status_fn")
guest_zgx_download_status_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u32, p3: u64, p4: i64, p5: ^G_zgx_str) {
	(cast(proc "c" (rawptr, rawptr, u32, u64, i64, G_zgx_str))f)(p0, p1, p2, p3, p4, p5^)
}

@(export, link_name = "zgx_guest_zgx_drag_fn")
guest_zgx_drag_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) -> bool {
	return (cast(proc "c" (rawptr, rawptr, rawptr) -> bool)f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_draggable_fn")
guest_zgx_draggable_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_draw_fn")
guest_zgx_draw_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: f32, p4: f32) {
	(cast(proc "c" (rawptr, rawptr, rawptr, f32, f32))f)(p0, p1, p2, p3, p4)
}

@(export, link_name = "zgx_guest_zgx_ease_fn")
guest_zgx_ease_fn :: proc "c" (f: rawptr, p0: rawptr, p1: f64) -> f64 {
	return (cast(proc "c" (rawptr, f64) -> f64)f)(p0, p1)
}

@(export, link_name = "zgx_guest_zgx_edit_fn")
guest_zgx_edit_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64, p3: rawptr, p4: uint, p5: rawptr, p6: uint) {
	(cast(proc "c" (rawptr, rawptr, u64, rawptr, uint, rawptr, uint))f)(p0, p1, p2, p3, p4, p5, p6)
}

@(export, link_name = "zgx_guest_zgx_effect_prepare_fn")
guest_zgx_effect_prepare_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u32, p3: u32, p4: uint) {
	(cast(proc "c" (rawptr, rawptr, u32, u32, uint))f)(p0, p1, p2, p3, p4)
}

@(export, link_name = "zgx_guest_zgx_effect_process_fn")
guest_zgx_effect_process_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint, p4: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr, uint, rawptr))f)(p0, p1, p2, p3, p4)
}

@(export, link_name = "zgx_guest_zgx_effect_tail_fn")
guest_zgx_effect_tail_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr) -> f64 {
	return (cast(proc "c" (rawptr, rawptr) -> f64)f)(p0, p1)
}

@(export, link_name = "zgx_guest_zgx_event_fn")
guest_zgx_event_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) -> bool {
	return (cast(proc "c" (rawptr, rawptr, rawptr) -> bool)f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_export_fn")
guest_zgx_export_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64, p3: rawptr) {
	(cast(proc "c" (rawptr, rawptr, u64, rawptr))f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_zgx_falloff_fn")
guest_zgx_falloff_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: f32) -> f32 {
	return (cast(proc "c" (rawptr, rawptr, f32) -> f32)f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_fetched_fn")
guest_zgx_fetched_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_files_fn")
guest_zgx_files_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint, p4: rawptr) -> bool {
	return (cast(proc "c" (rawptr, rawptr, rawptr, uint, rawptr) -> bool)f)(p0, p1, p2, p3, p4)
}

@(export, link_name = "zgx_guest_zgx_filter_bool_fn")
guest_zgx_filter_bool_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: bool) -> bool {
	return (cast(proc "c" (rawptr, rawptr, bool) -> bool)f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_filter_handler_fn")
guest_zgx_filter_handler_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr) -> bool {
	return (cast(proc "c" (rawptr, rawptr) -> bool)f)(p0, p1)
}

@(export, link_name = "zgx_guest_zgx_filter_items_fn")
guest_zgx_filter_items_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint, p4: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr, uint, rawptr))f)(p0, p1, p2, p3, p4)
}

@(export, link_name = "zgx_guest_zgx_filter_number_fn")
guest_zgx_filter_number_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: f64) -> f64 {
	return (cast(proc "c" (rawptr, rawptr, f64) -> f64)f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_filter_text_fn")
guest_zgx_filter_text_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint, p4: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr, uint, rawptr))f)(p0, p1, p2, p3, p4)
}

@(export, link_name = "zgx_guest_zgx_frames_fn")
guest_zgx_frames_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_free")
guest_zgx_free :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr) {
	(cast(proc "c" (rawptr, rawptr))f)(p0, p1)
}

@(export, link_name = "zgx_guest_zgx_fx_fn")
guest_zgx_fx_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr) -> rawptr {
	return (cast(proc "c" (rawptr, rawptr) -> rawptr)f)(p0, p1)
}

@(export, link_name = "zgx_guest_zgx_gpu_frame_fn")
guest_zgx_gpu_frame_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_gpu_free_fn")
guest_zgx_gpu_free_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr) {
	(cast(proc "c" (rawptr, rawptr))f)(p0, p1)
}

@(export, link_name = "zgx_guest_zgx_grid_row_fn")
guest_zgx_grid_row_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64) {
	(cast(proc "c" (rawptr, rawptr, u64))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_history_fn")
guest_zgx_history_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: ^G_zgx_str, p3: ^G_zgx_str) {
	(cast(proc "c" (rawptr, rawptr, G_zgx_str, G_zgx_str))f)(p0, p1, p2^, p3^)
}

@(export, link_name = "zgx_guest_zgx_issue_fn")
guest_zgx_issue_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u32, p3: rawptr, p4: uint) {
	(cast(proc "c" (rawptr, rawptr, u32, rawptr, uint))f)(p0, p1, p2, p3, p4)
}

@(export, link_name = "zgx_guest_zgx_item_build")
guest_zgx_item_build :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64, p3: u64) -> rawptr {
	return (cast(proc "c" (rawptr, rawptr, u64, u64) -> rawptr)f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_zgx_item_closed")
guest_zgx_item_closed :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64) {
	(cast(proc "c" (rawptr, rawptr, u64))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_item_draw_fn")
guest_zgx_item_draw_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: u64, p4: u64, p5: f32, p6: f32) {
	(cast(proc "c" (rawptr, rawptr, rawptr, u64, u64, f32, f32))f)(p0, p1, p2, p3, p4, p5, p6)
}

@(export, link_name = "zgx_guest_zgx_item_options")
guest_zgx_item_options :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64, p3: rawptr) {
	(cast(proc "c" (rawptr, rawptr, u64, rawptr))f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_zgx_items_fn")
guest_zgx_items_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_keyed_row")
guest_zgx_keyed_row :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64, p3: u64, p4: rawptr, p5: rawptr) {
	(cast(proc "c" (rawptr, rawptr, u64, u64, rawptr, rawptr))f)(p0, p1, p2, p3, p4, p5)
}

@(export, link_name = "zgx_guest_zgx_keys")
guest_zgx_keys :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64, p3: rawptr) {
	(cast(proc "c" (rawptr, rawptr, u64, rawptr))f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_zgx_media_text_fn")
guest_zgx_media_text_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint) {
	(cast(proc "c" (rawptr, rawptr, rawptr, uint))f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_zgx_menu_action_fn")
guest_zgx_menu_action_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint) {
	(cast(proc "c" (rawptr, rawptr, rawptr, uint))f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_zgx_moved_fn")
guest_zgx_moved_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64, p3: ^G_zgx_str) {
	(cast(proc "c" (rawptr, rawptr, u64, G_zgx_str))f)(p0, p1, p2, p3^)
}

@(export, link_name = "zgx_guest_zgx_navigation_fn")
guest_zgx_navigation_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: ^G_zgx_str, p3: bool, p4: u32, p5: ^G_zgx_str) -> bool {
	return (cast(proc "c" (rawptr, rawptr, G_zgx_str, bool, u32, G_zgx_str) -> bool)f)(p0, p1, p2^, p3, p4, p5^)
}

@(export, link_name = "zgx_guest_zgx_notified_fn")
guest_zgx_notified_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u32, p3: rawptr, p4: uint) {
	(cast(proc "c" (rawptr, rawptr, u32, rawptr, uint))f)(p0, p1, p2, p3, p4)
}

@(export, link_name = "zgx_guest_zgx_open_fn")
guest_zgx_open_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint, p4: rawptr, p5: uint) {
	(cast(proc "c" (rawptr, rawptr, rawptr, uint, rawptr, uint))f)(p0, p1, p2, p3, p4, p5)
}

@(export, link_name = "zgx_guest_zgx_paste_fn")
guest_zgx_paste_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint, p4: bool) -> bool {
	return (cast(proc "c" (rawptr, rawptr, rawptr, uint, bool) -> bool)f)(p0, p1, p2, p3, p4)
}

@(export, link_name = "zgx_guest_zgx_paths_fn")
guest_zgx_paths_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint, p4: rawptr, p5: uint) {
	(cast(proc "c" (rawptr, rawptr, rawptr, uint, rawptr, uint))f)(p0, p1, p2, p3, p4, p5)
}

@(export, link_name = "zgx_guest_zgx_payload_fn")
guest_zgx_payload_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64, p3: rawptr) -> bool {
	return (cast(proc "c" (rawptr, rawptr, u64, rawptr) -> bool)f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_zgx_pixels_fn")
guest_zgx_pixels_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u32, p3: u32, p4: rawptr, p5: uint) {
	(cast(proc "c" (rawptr, rawptr, u32, u32, rawptr, uint))f)(p0, p1, p2, p3, p4, p5)
}

@(export, link_name = "zgx_guest_zgx_player_event_fn")
guest_zgx_player_event_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_progress_fn")
guest_zgx_progress_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64, p3: u64) {
	(cast(proc "c" (rawptr, rawptr, u64, u64))f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_zgx_prompt_fn")
guest_zgx_prompt_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u32, p3: rawptr, p4: uint) {
	(cast(proc "c" (rawptr, rawptr, u32, rawptr, uint))f)(p0, p1, p2, p3, p4)
}

@(export, link_name = "zgx_guest_zgx_ref_copy_f")
guest_zgx_ref_copy_f :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint) {
	(cast(proc "c" (rawptr, rawptr, rawptr, uint))f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_zgx_render_progress_fn")
guest_zgx_render_progress_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64, p3: u64) -> bool {
	return (cast(proc "c" (rawptr, rawptr, u64, u64) -> bool)f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_zgx_reply_fn")
guest_zgx_reply_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: bool, p3: ^G_zgx_str) {
	(cast(proc "c" (rawptr, rawptr, bool, G_zgx_str))f)(p0, p1, p2, p3^)
}

@(export, link_name = "zgx_guest_zgx_resolve_fn")
guest_zgx_resolve_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u32, p3: rawptr) -> bool {
	return (cast(proc "c" (rawptr, rawptr, u32, rawptr) -> bool)f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_zgx_resolved_fn")
guest_zgx_resolved_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: ^G_zgx_str, p3: ^G_zgx_str, p4: bool) {
	(cast(proc "c" (rawptr, rawptr, G_zgx_str, G_zgx_str, bool))f)(p0, p1, p2^, p3^, p4)
}

@(export, link_name = "zgx_guest_zgx_row")
guest_zgx_row :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64, p3: rawptr) {
	(cast(proc "c" (rawptr, rawptr, u64, rawptr))f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_zgx_samples_fn")
guest_zgx_samples_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint, p4: u32, p5: u32) {
	(cast(proc "c" (rawptr, rawptr, rawptr, uint, u32, u32))f)(p0, p1, p2, p3, p4, p5)
}

@(export, link_name = "zgx_guest_zgx_scheme_fn")
guest_zgx_scheme_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr, rawptr))f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_zgx_scope_fn")
guest_zgx_scope_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_select_fn")
guest_zgx_select_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_server_event_fn")
guest_zgx_server_event_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_session_event_fn")
guest_zgx_session_event_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_setup")
guest_zgx_setup :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr) {
	(cast(proc "c" (rawptr, rawptr))f)(p0, p1)
}

@(export, link_name = "zgx_guest_zgx_snapshot_fn")
guest_zgx_snapshot_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: bool, p3: u32, p4: u32, p5: rawptr, p6: uint) {
	(cast(proc "c" (rawptr, rawptr, bool, u32, u32, rawptr, uint))f)(p0, p1, p2, p3, p4, p5, p6)
}

@(export, link_name = "zgx_guest_zgx_socket_fn")
guest_zgx_socket_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u32, p3: rawptr, p4: uint) {
	(cast(proc "c" (rawptr, rawptr, u32, rawptr, uint))f)(p0, p1, p2, p3, p4)
}

@(export, link_name = "zgx_guest_zgx_stage_fn")
guest_zgx_stage_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) -> rawptr {
	return (cast(proc "c" (rawptr, rawptr, rawptr) -> rawptr)f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_status_fn")
guest_zgx_status_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_submit")
guest_zgx_submit :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint) {
	(cast(proc "c" (rawptr, rawptr, rawptr, uint))f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_zgx_tab_label_fn")
guest_zgx_tab_label_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64, p3: rawptr) {
	(cast(proc "c" (rawptr, rawptr, u64, rawptr))f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_zgx_term_event_fn")
guest_zgx_term_event_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_text_fn")
guest_zgx_text_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint) {
	(cast(proc "c" (rawptr, rawptr, rawptr, uint))f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_zgx_tick_fn")
guest_zgx_tick_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr) -> bool {
	return (cast(proc "c" (rawptr, rawptr) -> bool)f)(p0, p1)
}

@(export, link_name = "zgx_guest_zgx_toast_fn")
guest_zgx_toast_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64, p3: rawptr, p4: uint) {
	(cast(proc "c" (rawptr, rawptr, u64, rawptr, uint))f)(p0, p1, p2, p3, p4)
}

@(export, link_name = "zgx_guest_zgx_token_shadows_fn")
guest_zgx_token_shadows_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint) {
	(cast(proc "c" (rawptr, rawptr, rawptr, uint))f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_zgx_track_fn")
guest_zgx_track_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint, p4: u64, p5: i64) {
	(cast(proc "c" (rawptr, rawptr, rawptr, uint, u64, i64))f)(p0, p1, p2, p3, p4, p5)
}

@(export, link_name = "zgx_guest_zgx_tree_children_fn")
guest_zgx_tree_children_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: uint, p4: rawptr, p5: uint) -> i64 {
	return (cast(proc "c" (rawptr, rawptr, rawptr, uint, rawptr, uint) -> i64)f)(p0, p1, p2, p3, p4, p5)
}

@(export, link_name = "zgx_guest_zgx_video_view_fn")
guest_zgx_video_view_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr, p3: rawptr) -> rawptr {
	return (cast(proc "c" (rawptr, rawptr, rawptr, rawptr) -> rawptr)f)(p0, p1, p2, p3)
}

@(export, link_name = "zgx_guest_zgx_web_event_fn")
guest_zgx_web_event_fn :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: rawptr) {
	(cast(proc "c" (rawptr, rawptr, rawptr))f)(p0, p1, p2)
}

@(export, link_name = "zgx_guest_zgx_window_build")
guest_zgx_window_build :: proc "c" (f: rawptr, p0: rawptr, p1: rawptr, p2: u64) -> rawptr {
	return (cast(proc "c" (rawptr, rawptr, u64) -> rawptr)f)(p0, p1, p2)
}
