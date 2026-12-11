package wasm

foreign import m3 {"../.try/libm3.a", "system:m"}

Env :: distinct rawptr
Rt :: distinct rawptr
Mod :: distinct rawptr
Fn :: distinct rawptr
Result :: cstring

Raw_Call :: proc "c" (rt: Rt, ctx: ^Import_Context, sp: [^]u64, mem: rawptr) -> rawptr

Import_Context :: struct {
	userdata: rawptr,
	function: Fn,
}

@(default_calling_convention = "c")
foreign m3 {
	m3_NewEnvironment :: proc() -> Env ---
	m3_FreeEnvironment :: proc(env: Env) ---
	m3_NewRuntime :: proc(env: Env, stack_bytes: u32, user: rawptr) -> Rt ---
	m3_FreeRuntime :: proc(rt: Rt) ---
	m3_ParseModule :: proc(env: Env, mod: ^Mod, bytes: [^]byte, n: u32) -> Result ---
	m3_FreeModule :: proc(mod: Mod) ---
	m3_LoadModule :: proc(rt: Rt, mod: Mod) -> Result ---
	m3_LinkRawFunctionEx :: proc(mod: Mod, module, function, signature: cstring, f: Raw_Call, user: rawptr) -> Result ---
	m3_FindFunction :: proc(f: ^Fn, rt: Rt, name: cstring) -> Result ---
	m3_FindFunctionIn :: proc(f: ^Fn, mod: Mod, name: cstring) -> Result ---
	m3_CallV :: proc(f: Fn, #c_vararg args: ..any) -> Result ---
	m3_GetResultsV :: proc(f: Fn, #c_vararg results: ..any) -> Result ---
	m3_GetMemory :: proc(mod: Mod, size: ^uint, index: u32) -> [^]byte ---
}
