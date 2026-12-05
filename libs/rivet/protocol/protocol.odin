package protocol

VERSION :: 9

Id :: string
Json :: string
Gateway_Id :: [4]byte
Request_Id :: [4]byte
Message_Index :: u16

Kv_Key :: []byte
Kv_Value :: []byte

Kv_Metadata :: struct {
	version:   []byte,
	update_ts: i64,
}

Kv_List_All_Query :: struct {}

Kv_List_Range_Query :: struct {
	start:     Kv_Key,
	end:       Kv_Key,
	exclusive: bool,
}

Kv_List_Prefix_Query :: struct {
	key: Kv_Key,
}

Kv_List_Query :: union #no_nil {
	Kv_List_All_Query,
	Kv_List_Range_Query,
	Kv_List_Prefix_Query,
}

Kv_Get_Request :: struct {
	keys: []Kv_Key,
}

Kv_List_Request :: struct {
	query:   Kv_List_Query,
	reverse: Maybe(bool),
	limit:   Maybe(u64),
}

Kv_Put_Request :: struct {
	keys:   []Kv_Key,
	values: []Kv_Value,
}

Kv_Delete_Request :: struct {
	keys: []Kv_Key,
}

Kv_Delete_Range_Request :: struct {
	start: Kv_Key,
	end:   Kv_Key,
}

Kv_Drop_Request :: struct {}

Kv_Error_Response :: struct {
	message: string,
}

Kv_Get_Response :: struct {
	keys:     []Kv_Key,
	values:   []Kv_Value,
	metadata: []Kv_Metadata,
}

Kv_List_Response :: struct {
	keys:     []Kv_Key,
	values:   []Kv_Value,
	metadata: []Kv_Metadata,
}

Kv_Put_Response :: struct {}
Kv_Delete_Response :: struct {}
Kv_Drop_Response :: struct {}

Kv_Request_Data :: union #no_nil {
	Kv_Get_Request,
	Kv_List_Request,
	Kv_Put_Request,
	Kv_Delete_Request,
	Kv_Delete_Range_Request,
	Kv_Drop_Request,
}

Kv_Response_Data :: union #no_nil {
	Kv_Error_Response,
	Kv_Get_Response,
	Kv_List_Response,
	Kv_Put_Response,
	Kv_Delete_Response,
	Kv_Drop_Response,
}

Sqlite_Dirty_Page :: struct {
	pgno:  u32,
	bytes: []byte,
}

Sqlite_Fetched_Page :: struct {
	pgno:  u32,
	bytes: Maybe([]byte),
}

Sqlite_Get_Pages_Request :: struct {
	actor_id:            Id,
	pgnos:               []u32,
	expected_generation: Maybe(u64),
	expected_head_txid:  Maybe(u64),
}

Sqlite_Get_Pages_Ok :: struct {
	pages:     []Sqlite_Fetched_Page,
	head_txid: Maybe(u64),
}

Sqlite_Error_Response :: struct {
	group:   string,
	code:    string,
	message: string,
}

Sqlite_Get_Pages_Response :: union #no_nil {
	Sqlite_Get_Pages_Ok,
	Sqlite_Error_Response,
}

Sqlite_Commit_Request :: struct {
	actor_id:            Id,
	dirty_pages:         []Sqlite_Dirty_Page,
	db_size_pages:       u32,
	now_ms:              i64,
	expected_generation: Maybe(u64),
	expected_head_txid:  Maybe(u64),
}

Sqlite_Commit_Ok :: struct {
	head_txid: Maybe(u64),
}

Sqlite_Commit_Response :: union #no_nil {
	Sqlite_Commit_Ok,
	Sqlite_Error_Response,
}

Sqlite_Commit_Stage_Begin_Request :: struct {
	actor_id:            Id,
	expected_generation: Maybe(u64),
	expected_head_txid:  Maybe(u64),
}

Sqlite_Commit_Stage_Begin_Ok :: struct {
	txid: u64,
}

Sqlite_Commit_Stage_Begin_Response :: union #no_nil {
	Sqlite_Commit_Stage_Begin_Ok,
	Sqlite_Error_Response,
}

Sqlite_Commit_Stage_Segment_Request :: struct {
	actor_id:            Id,
	expected_generation: Maybe(u64),
	txid:                u64,
	first_pgno:          u32,
	dirty_pages:         []Sqlite_Dirty_Page,
}

Sqlite_Commit_Stage_Segment_Ok :: struct {
	staged_bytes: u64,
}

Sqlite_Commit_Stage_Segment_Response :: union #no_nil {
	Sqlite_Commit_Stage_Segment_Ok,
	Sqlite_Error_Response,
}

Sqlite_Commit_Finalize_Request :: struct {
	actor_id:            Id,
	expected_generation: Maybe(u64),
	txid:                u64,
	new_db_size_pages:   u32,
	now_ms:              i64,
	segment_first_pgnos: []u32,
}

Sqlite_Commit_Finalize_Ok :: struct {
	head_txid: Maybe(u64),
}

Sqlite_Commit_Finalize_Response :: union #no_nil {
	Sqlite_Commit_Finalize_Ok,
	Sqlite_Error_Response,
}

Sqlite_Value_Null :: struct {}

Sqlite_Value_Integer :: struct {
	value: i64,
}

Sqlite_Value_Float :: struct {
	value: [8]byte,
}

Sqlite_Value_Text :: struct {
	value: string,
}

Sqlite_Value_Blob :: struct {
	value: []byte,
}

Sqlite_Value :: union #no_nil {
	Sqlite_Value_Null,
	Sqlite_Value_Integer,
	Sqlite_Value_Float,
	Sqlite_Value_Text,
	Sqlite_Value_Blob,
}

Sqlite_Query_Result :: struct {
	columns: []string,
	rows:    [][]Sqlite_Value,
}

Sqlite_Execute_Result :: struct {
	columns:            []string,
	rows:               [][]Sqlite_Value,
	changes:            i64,
	last_insert_row_id: Maybe(i64),
}

Sqlite_Exec_Request :: struct {
	namespace_id: Id,
	actor_id:     Id,
	generation:   u64,
	sql:          string,
}

Sqlite_Execute_Request :: struct {
	namespace_id: Id,
	actor_id:     Id,
	generation:   u64,
	sql:          string,
	params:       Maybe([]Sqlite_Value),
}

Sqlite_Batch_Statement :: struct {
	sql:    string,
	params: Maybe([]Sqlite_Value),
}

Sqlite_Execute_Batch_Request :: struct {
	namespace_id: Id,
	actor_id:     Id,
	generation:   u64,
	statements:   []Sqlite_Batch_Statement,
}

Sqlite_Exec_Ok :: struct {
	result: Sqlite_Query_Result,
}

Sqlite_Execute_Ok :: struct {
	result: Sqlite_Execute_Result,
}

Sqlite_Execute_Batch_Ok :: struct {
	results: []Sqlite_Execute_Result,
}

Sqlite_Exec_Response :: union #no_nil {
	Sqlite_Exec_Ok,
	Sqlite_Error_Response,
}

Sqlite_Execute_Response :: union #no_nil {
	Sqlite_Execute_Ok,
	Sqlite_Error_Response,
}

Sqlite_Execute_Batch_Response :: union #no_nil {
	Sqlite_Execute_Batch_Ok,
	Sqlite_Error_Response,
}

Stop_Code :: enum u8 {
	Ok,
	Error,
}

Actor_Name :: struct {
	metadata: Json,
}

Actor_Config :: struct {
	name:      string,
	key:       Maybe(string),
	create_ts: i64,
	input:     Maybe([]byte),
}

Actor_Checkpoint :: struct {
	actor_id:   Id,
	generation: u32,
	index:      i64,
}

Actor_Intent_Sleep :: struct {}
Actor_Intent_Stop :: struct {}

Actor_Intent :: union #no_nil {
	Actor_Intent_Sleep,
	Actor_Intent_Stop,
}

Actor_State_Running :: struct {}

Actor_State_Stopped :: struct {
	code:    Stop_Code,
	message: Maybe(string),
}

Actor_State :: union #no_nil {
	Actor_State_Running,
	Actor_State_Stopped,
}

Event_Actor_Intent :: struct {
	intent: Actor_Intent,
}

Event_Actor_State_Update :: struct {
	state: Actor_State,
}

Event_Actor_Set_Alarm :: struct {
	alarm_ts: Maybe(i64),
}

Event :: union #no_nil {
	Event_Actor_Intent,
	Event_Actor_State_Update,
	Event_Actor_Set_Alarm,
}

Event_Wrapper :: struct {
	checkpoint: Actor_Checkpoint,
	inner:      Event,
}

Preloaded_Kv_Entry :: struct {
	key:      Kv_Key,
	value:    Kv_Value,
	metadata: Kv_Metadata,
}

Preloaded_Kv :: struct {
	entries:            []Preloaded_Kv_Entry,
	requested_get_keys: []Kv_Key,
	requested_prefixes: []Kv_Key,
}

Hibernating_Request :: struct {
	gateway_id: Gateway_Id,
	request_id: Request_Id,
}

Actor_Fork_Link :: struct {
	actor_id:  Id,
	key:       Maybe(string),
	forked_at: i64,
}

Actor_Fork :: struct {
	fork_id:   []byte,
	actor_id:  Id,
	key:       Maybe(string),
	forked_at: i64,
	chain:     []Actor_Fork_Link,
}

Command_Start_Actor :: struct {
	config:               Actor_Config,
	hibernating_requests: []Hibernating_Request,
	preloaded_kv:         Maybe(Preloaded_Kv),
	fork:                 Maybe(Actor_Fork),
}

Stop_Actor_Reason :: enum u8 {
	Sleep_Intent,
	Stop_Intent,
	Destroy,
	Going_Away,
	Lost,
}

Command_Stop_Actor :: struct {
	reason: Stop_Actor_Reason,
}

Command :: union #no_nil {
	Command_Start_Actor,
	Command_Stop_Actor,
}

Command_Wrapper :: struct {
	checkpoint: Actor_Checkpoint,
	inner:      Command,
	group:      Maybe([]byte),
}

Message_Id :: struct {
	gateway_id:    Gateway_Id,
	request_id:    Request_Id,
	message_index: Message_Index,
}

To_Envoy_Request_Start :: struct {
	actor_id:         Id,
	actor_generation: Maybe(u32),
	method:           string,
	path:             string,
	headers:          map[string]string,
	body:             Maybe([]byte),
	stream:           bool,
	response_stream:  bool,
	group:            Maybe([]byte),
}

To_Envoy_Request_Chunk :: struct {
	body:   []byte,
	finish: bool,
}

To_Rivet_Request_Body_Window_Update :: struct {
	consumed_bytes: u64,
}

To_Rivet_Request_Body_Cancel :: struct {}

Http_Stream_Abort_Reason_Kind :: enum u8 {
	Unknown,
	Cancelled,
	Handler_Error,
	Internal_Error,
}

Http_Stream_Abort_Reason :: struct {
	kind:   Http_Stream_Abort_Reason_Kind,
	detail: Maybe(string),
}

To_Envoy_Request_Abort :: struct {
	actor_id:         Maybe(Id),
	actor_generation: Maybe(u32),
	reason:           Http_Stream_Abort_Reason,
}

To_Envoy_Request_Body_Cancel :: struct {}

To_Rivet_Response_Start :: struct {
	status:  u16,
	headers: map[string]string,
	body:    Maybe([]byte),
	stream:  bool,
}

To_Rivet_Response_Chunk :: struct {
	body:   []byte,
	finish: bool,
}

To_Envoy_Response_Body_Window_Update :: struct {
	consumed_bytes: u64,
}

To_Rivet_Response_Abort :: struct {
	reason: Http_Stream_Abort_Reason,
}

To_Envoy_Web_Socket_Open :: struct {
	actor_id:         Id,
	actor_generation: Maybe(u32),
	path:             string,
	headers:          map[string]string,
	group:            Maybe([]byte),
}

To_Envoy_Web_Socket_Message :: struct {
	data:   []byte,
	binary: bool,
}

To_Envoy_Web_Socket_Close :: struct {
	code:   Maybe(u16),
	reason: Maybe(string),
}

To_Rivet_Web_Socket_Open :: struct {
	can_hibernate: bool,
}

To_Rivet_Web_Socket_Message :: struct {
	data:   []byte,
	binary: bool,
}

To_Rivet_Web_Socket_Message_Ack :: struct {
	index: Message_Index,
}

To_Rivet_Web_Socket_Close :: struct {
	code:      Maybe(u16),
	reason:    Maybe(string),
	hibernate: bool,
}

To_Rivet_Tunnel_Message_Kind :: union #no_nil {
	To_Rivet_Response_Start,
	To_Rivet_Response_Chunk,
	To_Rivet_Response_Abort,
	To_Rivet_Request_Body_Window_Update,
	To_Rivet_Request_Body_Cancel,
	To_Rivet_Web_Socket_Open,
	To_Rivet_Web_Socket_Message,
	To_Rivet_Web_Socket_Message_Ack,
	To_Rivet_Web_Socket_Close,
}

To_Rivet_Tunnel_Message :: struct {
	message_id:   Message_Id,
	message_kind: To_Rivet_Tunnel_Message_Kind,
}

To_Envoy_Tunnel_Message_Kind :: union #no_nil {
	To_Envoy_Request_Start,
	To_Envoy_Request_Chunk,
	To_Envoy_Request_Abort,
	To_Envoy_Request_Body_Cancel,
	To_Envoy_Response_Body_Window_Update,
	To_Envoy_Web_Socket_Open,
	To_Envoy_Web_Socket_Message,
	To_Envoy_Web_Socket_Close,
}

To_Envoy_Tunnel_Message :: struct {
	message_id:   Message_Id,
	message_kind: To_Envoy_Tunnel_Message_Kind,
}

To_Envoy_Ping :: struct {
	ts: i64,
}

To_Rivet_Metadata :: struct {
	prepopulate_actor_names: Maybe(map[string]Actor_Name),
	metadata:                Maybe(Json),
}

To_Rivet_Events :: distinct []Event_Wrapper

To_Rivet_Ack_Commands :: struct {
	last_command_checkpoints: []Actor_Checkpoint,
}

To_Rivet_Stopping :: struct {}

To_Rivet_Pong :: struct {
	ts: i64,
}

To_Rivet_Kv_Request :: struct {
	actor_id:   Id,
	request_id: u32,
	data:       Kv_Request_Data,
}

To_Rivet_Sqlite_Get_Pages_Request :: struct {
	request_id: u32,
	data:       Sqlite_Get_Pages_Request,
}

To_Rivet_Sqlite_Commit_Request :: struct {
	request_id: u32,
	data:       Sqlite_Commit_Request,
}

To_Rivet_Sqlite_Commit_Stage_Begin_Request :: struct {
	request_id: u32,
	data:       Sqlite_Commit_Stage_Begin_Request,
}

To_Rivet_Sqlite_Commit_Stage_Segment_Request :: struct {
	request_id: u32,
	data:       Sqlite_Commit_Stage_Segment_Request,
}

To_Rivet_Sqlite_Commit_Finalize_Request :: struct {
	request_id: u32,
	data:       Sqlite_Commit_Finalize_Request,
}

To_Rivet_Sqlite_Exec_Request :: struct {
	request_id: u32,
	data:       Sqlite_Exec_Request,
}

To_Rivet_Sqlite_Execute_Request :: struct {
	request_id: u32,
	data:       Sqlite_Execute_Request,
}

To_Rivet_Sqlite_Execute_Batch_Request :: struct {
	request_id: u32,
	data:       Sqlite_Execute_Batch_Request,
}

To_Rivet :: union #no_nil {
	To_Rivet_Metadata,
	To_Rivet_Events,
	To_Rivet_Ack_Commands,
	To_Rivet_Stopping,
	To_Rivet_Pong,
	To_Rivet_Kv_Request,
	To_Rivet_Tunnel_Message,
	To_Rivet_Sqlite_Get_Pages_Request,
	To_Rivet_Sqlite_Commit_Request,
	To_Rivet_Sqlite_Commit_Stage_Begin_Request,
	To_Rivet_Sqlite_Commit_Stage_Segment_Request,
	To_Rivet_Sqlite_Commit_Finalize_Request,
	To_Rivet_Sqlite_Exec_Request,
	To_Rivet_Sqlite_Execute_Request,
	To_Rivet_Sqlite_Execute_Batch_Request,
}

Protocol_Metadata :: struct {
	envoy_lost_threshold:      i64,
	actor_stop_threshold:      i64,
	max_response_payload_size: u64,
}

To_Envoy_Init :: struct {
	metadata: Protocol_Metadata,
}

To_Envoy_Commands :: distinct []Command_Wrapper

To_Envoy_Ack_Events :: struct {
	last_event_checkpoints: []Actor_Checkpoint,
}

To_Envoy_Kv_Response :: struct {
	request_id: u32,
	data:       Kv_Response_Data,
}

To_Envoy_Sqlite_Get_Pages_Response :: struct {
	request_id: u32,
	data:       Sqlite_Get_Pages_Response,
}

To_Envoy_Sqlite_Commit_Response :: struct {
	request_id: u32,
	data:       Sqlite_Commit_Response,
}

To_Envoy_Sqlite_Commit_Stage_Begin_Response :: struct {
	request_id: u32,
	data:       Sqlite_Commit_Stage_Begin_Response,
}

To_Envoy_Sqlite_Commit_Stage_Segment_Response :: struct {
	request_id: u32,
	data:       Sqlite_Commit_Stage_Segment_Response,
}

To_Envoy_Sqlite_Commit_Finalize_Response :: struct {
	request_id: u32,
	data:       Sqlite_Commit_Finalize_Response,
}

To_Envoy_Sqlite_Exec_Response :: struct {
	request_id: u32,
	data:       Sqlite_Exec_Response,
}

To_Envoy_Sqlite_Execute_Response :: struct {
	request_id: u32,
	data:       Sqlite_Execute_Response,
}

To_Envoy_Sqlite_Execute_Batch_Response :: struct {
	request_id: u32,
	data:       Sqlite_Execute_Batch_Response,
}

To_Envoy_Sqlite_Prove_Tail :: struct {
	actor_id:   Id,
	generation: u32,
}

To_Envoy :: union #no_nil {
	To_Envoy_Init,
	To_Envoy_Commands,
	To_Envoy_Ack_Events,
	To_Envoy_Kv_Response,
	To_Envoy_Tunnel_Message,
	To_Envoy_Ping,
	To_Envoy_Sqlite_Get_Pages_Response,
	To_Envoy_Sqlite_Commit_Response,
	To_Envoy_Sqlite_Commit_Stage_Begin_Response,
	To_Envoy_Sqlite_Commit_Stage_Segment_Response,
	To_Envoy_Sqlite_Commit_Finalize_Response,
	To_Envoy_Sqlite_Exec_Response,
	To_Envoy_Sqlite_Execute_Response,
	To_Envoy_Sqlite_Execute_Batch_Response,
	To_Envoy_Sqlite_Prove_Tail,
}
