//! Addresses of `godfather2.exe` PC 1.0.789.0 used by the module.
//!
//! Found with Ghidra 12.2 (headless analysis of this executable) and checked
//! in the running game; the evidence for each is in
//! `docs/analysis/live-link.md` §2–§5. [`crate::edition::CHECKS`] holds the
//! bytes of the code that proves them: the module refuses a build where
//! they differ.

// --- Main loop -----------------------------------------------------------

/// `call 0x00439FA0` at the top of every pass of the main loop
/// (`0x0068AEB0`, before the current state runs its frame). The module
/// replaces the target of this call: its hook runs on the main thread,
/// between frames, where it reads and changes the game.
pub const FRAME_CALL: u32 = 0x0068_B04B;
/// The function that call reaches (`cdecl`, no arguments, `bool` in `AL`).
pub const FRAME_CALLEE: u32 = 0x0043_9FA0;
/// Dispatcher of main loop states (pointer); `+4`: the current state.
pub const LOOP_DISPATCHER: u32 = 0x0112_980C;
/// Vtables of the three states (`0x0068AEB0`, constructors `0x0067C390`,
/// `0x0067C590`).
pub const VTABLE_INIT_LOOP: u32 = 0x00D5_A1F8;
pub const VTABLE_FRONTEND_LOOP: u32 = 0x00D5_7758;
pub const VTABLE_GAME_LOOP: u32 = 0x00D5_7728;
/// Slot `+0x2C` of the `GameMainLoop` vtable: its update, called once a
/// frame by its method `+0xC` (`0x0067C290`, run by `0x00683450`) between
/// the start of the frame (`0x0068BAF0(1)`) and its end (`0x0068BCD0(1)`);
/// it returns the state's status. The module puts its second hook here:
/// writes run inside the frame, where the game's own messages and teleports
/// run.
pub const GAME_LOOP_UPDATE_SLOT: u32 = 0x00D5_7754;
/// What the slot holds: the update of `GameMainLoop`.
pub const GAME_LOOP_UPDATE: u32 = 0x0067_D160;
/// `call 0x0067C9F0` in the start state (`InitOnceMainLoop`, `-stream` of
/// `cmd.txt`): asks for the streams of the level before the handlers of the
/// resource types exist. They are made when `GameMainLoop` is entered
/// ([`GAME_LOOP_HANDLERS`]), which asks for the same streams again
/// ([`GAME_STREAM_CALL`]). When the disk is quick enough, the first resource
/// (`mnl` of `gf2/globals_global`) arrives in between and the game crashes
/// at `0x0042138B`. The module takes this call out
/// (`docs/analysis/launch-flags.md` §3.4).
pub const EARLY_STREAM_CALL: u32 = 0x0067_CE33;
/// What stands there instead: the caller itself takes the two arguments
/// off the stack and does not look at the result.
pub const EARLY_STREAM_NOP: [u8; 5] = [0x90; 5];
/// The entry of `GameMainLoop` makes the handlers of the resource types
/// (`call 0x006817C0`).
pub const GAME_LOOP_HANDLERS: u32 = 0x0067_D09D;
/// `call 0x0067C9F0` of `GameMainLoop`: the request that stays, after the
/// handlers of the types are made.
pub const GAME_STREAM_CALL: u32 = 0x0067_D10E;
/// The function both call: `bool (const char* folder, const char* names)`,
/// `cdecl`.
pub const STREAM_LIST_REQUEST: u32 = 0x0067_C9F0;
/// The render command buffer of the frame (pointer). Set only inside a
/// frame; screen fades of a teleport write into it (`0x0040C1F0`).
pub const FRAME_COMMANDS: u32 = 0x0120_6880;

// --- Player ---------------------------------------------------------------

/// Player list (pointer): `+4` array of pointers, `+0xC` count. Each entry
/// points `0x1F30` bytes into its `Player` (`0x007DD044`), and its virtual
/// method `+0xC` returns the player (`0x0040E0A0`, `0x00469230`).
pub const PLAYER_LIST: u32 = 0x0122_33A0;
/// Offset of the list entry inside `Player`.
pub const PLAYER_ENTRY_OFFSET: u32 = 0x1F30;
/// Matrix of an `Entity` (and of `Player`): rows right, up, forward,
/// translation (`0x00471610`, constructor `0x0046E6B0`). It is the local
/// matrix of the node at `+0x90`; the node's world matrix is at `+0x90` and
/// equals this one while the node has no parent ([`ENTITY_PARENT`]).
pub const ENTITY_MATRIX: u32 = 0xD0;
/// Player state word; bit 7 set: the game does not teleport him now
/// (`0x007DD050`).
pub const PLAYER_STATE: u32 = 0x24A0;
/// Virtual method `+0x14C` of `Player` called before a teleport with
/// `(0x46F5C7B4, 1, 0)` (`0x007DD062`).
pub const PLAYER_PREPARE_METHOD: u32 = 0x14C;
pub const PLAYER_PREPARE_ARG: u32 = 0x46F5_C7B4;
/// `Player::Teleport(this, const Matrix*, flags, MessageHandle* done,
/// Partitions*)` — `thiscall`, callee pops 16 bytes; what
/// `PlayerTeleportRelay` calls (`0x007DD117`).
pub const PLAYER_TELEPORT: u32 = 0x0079_E3C0;

// --- Input ------------------------------------------------------------------

/// Controller manager (pointer); `+0x14`: the port (byte) of the controller
/// that plays — `0x0F` the keyboard and mouse, below `0x10` a device,
/// `0x12`/`0x13` none (`0x0068CBC0`, `0x0068C7A0`, `0x0068C7E0`).
pub const CONTROLLER_MANAGER: u32 = 0x0112_9814;
pub const CONTROLLER_PORT: u32 = 0x14;
/// Port (`u32`) the player reads his input from. Only the constructor of
/// `Player` sets it, from the controller manager (`0x007A2A5A`): below
/// `0x10` that port, else 0; `0x12` in network play. A start with `-stream`
/// makes the player before the manager has a port (the update of
/// `GameMainLoop` gives it one when the level is loaded, `0x0067D1ED`), so
/// the player listens to port 0 and the keyboard (15) does nothing.
pub const PLAYER_INPUT_PORT: u32 = 0x2498;
/// Input manager (pointer): per port a record of `0x18` bytes from `+0x14`,
/// whose first byte says the port is in use; the constructor of `Player`
/// sets it with `0x00444D20(port, 1)`.
pub const INPUT_MANAGER: u32 = 0x0122_3430;
pub const INPUT_PORT_RECORDS: u32 = 0x14;
pub const INPUT_PORT_RECORD_SIZE: u32 = 0x18;
/// Action maps of the ports (pointer): per port a block of `0x168` bytes;
/// `+0x10` the number of maps on the port's stack, `+0x14` the stack (map
/// pointers, the top last). The player asks for an action on his port
/// (`0x0079E920` → `0x00465700`, `0x00465660`), so his maps must be on it.
/// A map: `+8` count of users (byte), `+9` its name (`0x00464930`), e.g.
/// `basic_aiming_player`.
pub const ACTION_MAPS: u32 = 0x0122_3464;
pub const ACTION_MAPS_PORT_SIZE: u32 = 0x168;
pub const ACTION_MAPS_COUNT: u32 = 0x10;
pub const ACTION_MAPS_STACK: u32 = 0x14;
pub const ACTION_MAP_NAME: u32 = 9;
/// `bool Push(this, u8 port, const char* name, bool)` — `thiscall`, callee
/// pops 12 bytes: puts the map of that name on the port (`0x0079B5EE`, the
/// player's message handler, pushes with his port).
pub const ACTION_MAP_PUSH: u32 = 0x0046_4960;
/// `Pop(this, u8 port)` — `thiscall`, callee pops 4 bytes: takes the top map
/// off the port (`0x007A7485`, the destructor of `Player`).
pub const ACTION_MAP_POP: u32 = 0x0046_4A10;

// --- Camera ---------------------------------------------------------------

/// Camera manager (pointer). When `+0x154` is not zero, `+0x14` is the
/// camera the game renders from, else the one of the thread's TLS slot 0 at
/// `+0x24` (`0x0040E0A0`, which uses it for the sound listener when the
/// byte `0x01205248` is set). In a level it is the static camera object
/// `0x01207DB0`.
pub const CAMERA_MANAGER: u32 = 0x0122_339C;
pub const CAMERA_CURRENT: u32 = 0x14;
pub const CAMERA_FLAG: u32 = 0x154;
/// The camera's world matrix (translation `+0x70`); `+0` holds its inverse.
pub const CAMERA_MATRIX: u32 = 0x40;
/// Six frustum planes (normal, distance) after the matrices.
pub const CAMERA_PLANES: u32 = 0x80;

// --- SimGroup objects ------------------------------------------------------

/// SimManager (pointer): `+0x48` buckets and `+0x4C` bucket count of the
/// table of classes; each class record: `[0]` class hash, `[4]` first
/// object, `[6]` next record of the bucket; objects of a class are chained
/// through `+8` (`0x004467C0`).
pub const SIM_MANAGER: u32 = 0x0122_3410;
pub const SIM_CLASS_BUCKETS: u32 = 0x48;
pub const SIM_CLASS_BUCKET_COUNT: u32 = 0x4C;
/// Object fields (`0x0046C590`, `0x004467C0`): the key of the table above
/// (a small group number, not the class) and the GUID.
pub const OBJECT_GROUP: u32 = 0x1C;
pub const OBJECT_GUID: u32 = 0x20;
/// Registry of SimGroup classes (`0x004833A0`, `0x00483720`): pointer to
/// a sorted array, `+4` count; an entry is `{hash, factory, name, size}`.
pub const CLASS_REGISTRY: u32 = 0x0122_39BC;
/// The message listener inside every object (`Base` `+0x3C`): the bus calls
/// its virtual method `+4` with the message (`0x00408A00`, `0x007DD130`).
pub const OBJECT_LISTENER: u32 = 0x3C;
/// Virtual method `+0x10` of an object: `bool As(u32 class, void** out)`
/// (`0x007DCCD0`).
pub const OBJECT_AS_METHOD: u32 = 0x10;
/// Hash of `Entity` (objects with a world matrix).
pub const CLASS_ENTITY: u32 = 0x3852_3FC3;

// --- Messages ---------------------------------------------------------------

/// Table of messages (pointer to 4096 buckets, `hash & 0xFFF`); an entry:
/// `[0]` next, `[1]` listener blocks, `[3]` pending removals, `[4]` hash,
/// `+0x16` flags (`0x00408A00`).
pub const MESSAGE_TABLE: u32 = 0x0116_2380;
/// `bool Send(Message* m, bool force)` — `cdecl`; a message is
/// `{u32 hash, u32 data, u8 sent}` (`0x004C82C0`, Lua `SendMessage`).
pub const MESSAGE_SEND: u32 = 0x0040_8A00;

// --- Lua -----------------------------------------------------------------

/// Lua manager (pointer); `+0x18` is the `lua_State` of the game's scripts
/// (`0x00480D90`).
pub const LUA_MANAGER: u32 = 0x0122_33F4;
pub const LUA_MANAGER_STATE: u32 = 0x18;
/// `int load(lua_State* L, size_t size)` with the buffer in `ECX` and the
/// chunk name in `EAX` — `luaL_loadbuffer` (`0x004CB0C0`, `0x0062E4C0`).
pub const LUA_LOAD_BUFFER: u32 = 0x0062_9280;
/// `int luaD_pcall(Pfunc f, void* ud, ptrdiff_t old_top)` with `L` in
/// `ESI` and the error function in `EDX`, `cdecl` (`0x006293C0`).
pub const LUA_PCALL: u32 = 0x0063_6570;
/// `f_call` of `lua_pcall`: `ud` is `{StkId func; int nresults}`.
pub const LUA_F_CALL: u32 = 0x0062_61E0;

// --- Time and streams ---------------------------------------------------------

/// Simulation time in milliseconds (`u32`; Lua `GetSimTime`, `0x0046A850`).
pub const SIM_TIME_MS: u32 = 0x0120_5224;
/// The `TimeOfDayManager` object (pointer, a SimGroup object).
pub const TIME_OF_DAY: u32 = 0x0112_A53C;
/// Hours, minutes, seconds (`u32` each) of the time of day.
pub const TIME_OF_DAY_HMS: u32 = 0x64;
/// StreamManager (pointer); `+0x6C` list of loaded streams, next at `+4`,
/// name pointer `+8`, name length `+0xC` (`0x00405F40`).
pub const STREAM_MANAGER: u32 = 0x0122_337C;
pub const STREAM_LIST: u32 = 0x6C;

/// Code of the executable: calls and vtables must point here.
pub const TEXT_START: u32 = 0x0040_1000;
pub const TEXT_END: u32 = 0x00D5_435A;

// --- Journal (stage 49) ------------------------------------------------------

/// Import slot of `OutputDebugStringA` (`KERNEL32`). Every debug print of
/// the game goes through it: the printf of `0x0065BC40` (memory and timer
/// statistics, its own listeners at `0x01205A54`), FESL, asserts
/// (`0x006458F0`). The module puts its function into the slot and calls
/// what was there.
pub const IAT_OUTPUT_DEBUG_STRING: u32 = 0x00D5_50C4;
/// Lua `print` of the game (`0x0046BCE0`, not the stock one at
/// `0x0062D560`): it joins the arguments, finds the script and line of its
/// caller (`lua_getinfo "Sl"`) and calls the function in this pointer with
/// `(script, line, what, text)`, `cdecl`. In the release build it holds an
/// empty function (`0x0046BFC0`, `ret`; no code writes the pointer), so
/// prints went nowhere; the module puts its own there and calls that one
/// after it.
pub const LUA_PRINT_CALLBACK: u32 = 0x0110_A6C0;
/// `luaD_rawrunprotected(L, f, ud)` — `cdecl`, returns Lua's status. It runs
/// every protected call: `lua_pcall` and the game's calls (`0x00636570`),
/// the parser (`0x006366F0`) and `lua_resume` (`0x00636440`). When it
/// returns an error, the message is on top of the stack and the call stack
/// (`L->ci`) is not unwound yet: the module reads both there.
pub const LUA_RAW_RUN_PROTECTED: u32 = 0x0063_5AB0;
/// `luaG_errormsg` (`L` in `ESI`): every run time error passes here
/// (`lua_error` `0x00627BD0`, `luaG_runerror`) while the interpreter that
/// raised it still runs; then it calls the error handler and throws
/// (`0x00635A80`). The module jumps from its first five bytes
/// (`mov eax,[esi+0x54]; test eax,eax`) to read the call stack with the
/// current lines, and goes on at [`LUA_ERRORMSG_RESUME`].
pub const LUA_ERRORMSG: u32 = 0x0063_38A0;
pub const LUA_ERRORMSG_RESUME: u32 = 0x0063_38A5;
/// The calls of [`LUA_RAW_RUN_PROTECTED`] the module hooks.
pub const LUA_PROTECTED_CALLS: [u32; 3] = [0x0063_65A0, 0x0063_6722, 0x0063_6488];
/// `lua_State` of Lua 5.0 (`0x00636570`, `0x00632AA0`): stack top, first
/// slot, current `CallInfo`, the first `CallInfo`.
pub const LUA_TOP: u32 = 0x08;
pub const LUA_STACK: u32 = 0x1C;
pub const LUA_CI: u32 = 0x14;
pub const LUA_BASE_CI: u32 = 0x28;
/// `CallInfo` (0x18 bytes): `base` `+0`, `state` `+8` (bit 0: a C
/// function, bit 1: its `pc` is a local of the running interpreter),
/// `savedpc` `+0xC`, `pc` `+0x10`, `tailcalls` `+0x14` (`0x00632AA0`).
pub const LUA_CI_SIZE: u32 = 0x18;
pub const LUA_CI_STATE: u32 = 0x08;
pub const LUA_CI_SAVEDPC: u32 = 0x0C;
pub const LUA_CI_PC: u32 = 0x10;
pub const LUA_CI_TAILCALLS: u32 = 0x14;
/// Closure: `isC` byte `+6`, `Proto*` (Lua) or the C function at `+0xC`
/// (`0x00632D40`).
pub const LUA_CLOSURE_IS_C: u32 = 0x06;
pub const LUA_CLOSURE_PROTO: u32 = 0x0C;
/// `Proto`: code `+0xC`, line of each instruction `+0x14`, source name
/// (`TString*`) `+0x20`, sizes of code and lines `+0x2C`, `+0x30`, line
/// where the function starts `+0x3C` (`0x00632AA0`, `0x00632D40`).
pub const LUA_PROTO_CODE: u32 = 0x0C;
pub const LUA_PROTO_LINEINFO: u32 = 0x14;
pub const LUA_PROTO_SOURCE: u32 = 0x20;
pub const LUA_PROTO_SIZECODE: u32 = 0x2C;
pub const LUA_PROTO_SIZELINEINFO: u32 = 0x30;
pub const LUA_PROTO_LINEDEFINED: u32 = 0x3C;
/// `TString`: length `+0xC`, text `+0x10`.
pub const LUA_STRING_LEN: u32 = 0x0C;
pub const LUA_STRING_TEXT: u32 = 0x10;
/// Where the bus continues after the five bytes the module's jump takes
/// (`push ecx; mov edx,[esp+8]` at [`MESSAGE_SEND`]).
pub const MESSAGE_SEND_RESUME: u32 = 0x0040_8A05;

// --- Where the bus calls a listener (stage 78) -------------------------------
//
// A handler is `listener->vtable[1](message)`, `thiscall` with one argument
// it removes itself. Three places call it, each with five bytes of whole
// instructions without relative operands that a `call` of the module's
// thunk replaces; the listener is in ECX at all three.

/// The broadcast `0x00408A00`: `mov edx,[eax+4]; call edx` (EAX — the
/// listener's method table).
pub const MESSAGE_CALL_BROADCAST: u32 = 0x0040_8A8B;
/// Delivery to one listener, `0x00408BF0(message, listener, force)`:
/// `and bl,1; call edx` (EAX — the method table).
pub const MESSAGE_CALL_DIRECT: u32 = 0x0040_8C31;
/// The delayed queue (`0x00440760`) delivering to the listener an entry
/// names: `and bl,1; call eax` (EAX — the handler itself).
pub const MESSAGE_CALL_QUEUE: u32 = 0x0044_0819;
/// Where each of the three goes on (the return address of the handler's
/// caller, which the module's mark on the stack is told by).
pub const MESSAGE_CALL_RETURNS: [u32; 3] = [0x0040_8A90, 0x0040_8C36, 0x0044_081E];
/// Where the bus returns to when `0x0045C400(variable, data, force)` called
/// it: a wrapper 25 places of the game send through. The place that sent the
/// message is then the wrapper's caller.
pub const MESSAGE_SEND_WRAPPER_RETURN: u32 = 0x0045_C428;
/// Method table of the game's object pointer as message data:
/// `{table, object + 0x48, next}` (constructor `0x0045CA00`).
pub const MESSAGE_DATA_OBJECT_VTABLE: u32 = 0x00E3_1E2C;
/// What the object pointer of message data points to: `object + 0x48`.
pub const MESSAGE_DATA_OBJECT_ANCHOR: u32 = 0x48;
/// Flags word of an object (`+0x14`); the SimManager sets `0x20000000` when
/// it registers it (`0x004467C0`).
pub const OBJECT_FLAGS: u32 = 0x14;
/// Flags of the object's message listener (`+0x3C` + 4): bit 0 — switched
/// on (`0x0046C590` sets `1 | 0x12`; the bus checks it at `0x00408A7B`).
pub const OBJECT_LISTENER_FLAGS: u32 = 0x40;
/// A loaded stream (record of the list at `StreamManager+0x6C`): its id at
/// `+0x1C` is the group of every object it made (`0x00446E9D`,
/// `0x00405F40`).
pub const STREAM_ID: u32 = 0x1C;

// --- Stage 35: live debugging ---------------------------------------------------------

/// The variable holding the hash of `iMsgBeforeRender` (registered at start
/// up): the drawing of a level frame (`0x0040E1F0`) sends it through the bus
/// first, before it picks the view and records the commands of the frame.
/// The free camera of the module sets the view in its bus hook then.
pub const BEFORE_RENDER_HASH: u32 = 0x0120_6960;
/// The drawing of a level frame: `call 0x00408A00` with `iMsgBeforeRender`
/// (`0x0040E222`), then the view `*(*0x0122339C + 0x14)` (or slot 0 of TLS
/// `+0x24`).
pub const FRAME_DRAW: u32 = 0x0040_E1F0;
/// Sets the world matrix of a view: `EAX` the view, `ESI` the matrix (16
/// floats aligned on 16 — `MOVAPS`), on the stack `bool invert` (the callee
/// pops it, `RET 4`). Copies it to `+0x40`, makes the inverse (`+0`,
/// `0x0056C640`) and the planes (`+0x80`, `0x00423900`) and, on the main
/// thread, records the command that hands it to the render thread's copy
/// of the view (`0x00422C50`).
pub const VIEW_SET_MATRIX: u32 = 0x0042_2D40;
/// Textures by name hash: `*0x012058E0` — 4096 buckets by `hash & 0xFFF`;
/// a node is the texture object: name hash `+0x34`, next `+0x38`, handle
/// `+4` (lookup `0x00611000`).
pub const TEXTURE_MAP: u32 = 0x0120_58E0;
pub const TEXTURE_NODE_NAME: u32 = 0x34;
pub const TEXTURE_NODE_NEXT: u32 = 0x38;
pub const TEXTURE_NODE_HANDLE: u32 = 0x04;
/// The table of textures: 4096 entries of 0x38 bytes, a handle is the
/// index. Entry: `+0` state (2–3 made, 4 locked), `+1` levels, `+2` width,
/// `+4` height (u16), `+8` format (index of `0x00F15860`), `+0xC` flags (2
/// cube, 4 volume, 8 render target), `+0x14` the `IDirect3DBaseTexture9`,
/// `+0x30` pool (1 managed) — `0x00618640`, `0x00606AC0`.
pub const TEXTURE_TABLE: u32 = 0x011A_0F28;
pub const TEXTURE_ENTRY: u32 = 0x38;
/// The command "fill the levels of texture `handle` from `data`" of the
/// texture loader (`0x00619EF0` writes it, the render thread runs
/// `0x0061A5F0` → `0x00619F50` → `0x00606AC0`): four words in the frame's
/// command buffer — this pointer, the handle, the size, the data.
pub const TEXTURE_FILL_COMMAND: u32 = 0x0112_78A4;
/// The texture loader (`*0x01223558`): its list of uploads in flight `+0x20`
/// (entries of 0x14 bytes, handle at `+4`), their number `+0x24`
/// (`0x00619EA0`). A texture in that list is being loaded by the game: the
/// module leaves it alone.
pub const TEXTURE_LOADER: u32 = 0x0122_3558;
pub const TEXTURE_LOADER_PENDING: u32 = 0x20;
pub const TEXTURE_LOADER_PENDING_COUNT: u32 = 0x24;

// --- Stage 48: the world and the state of the game ---------------------------

/// `TimeOfDayManager::SetTime(this, year, day, hour, minute, second)` —
/// `thiscall`, callee pops 0x14: clamps the values, writes `+0x5C..+0x6C`
/// and sends the change through the bus (`0x0112DB74`) so sky, fog and
/// light follow; what `SetTimeOfDay` calls (`0x00825D43`).
pub const TIME_OF_DAY_SET: u32 = 0x0082_69F0;
/// Year and day of the year before the hours (`+0x5C`, `+0x60`).
pub const TIME_OF_DAY_YEAR: u32 = 0x5C;
/// Game seconds per real second (`f32`): the tick of the manager
/// (`0x00826B70`) advances the clock by it; `SetTimeOfDay` writes it
/// (`0x00825D6A`) or copies the level's rate from `+0x74` (`0x00825D4E`).
pub const TIME_OF_DAY_RATE: u32 = 0x70;
pub const TIME_OF_DAY_DEFAULT_RATE: u32 = 0x74;
/// The rain (`WeatherManager`, pointer; `0x00836CD5`): flags `+0x84`, length
/// and time of the current rain `+0xB0`, `+0xB4`. No SimGroup of the game
/// makes one.
pub const WEATHER_MANAGER: u32 = 0x0112_AFF4;
pub const WEATHER_FLAGS: u32 = 0x84;
pub const WEATHER_RAIN_LENGTH: u32 = 0xB0;
/// `u32 Request(this, const char* name, f32 priority, u32 flags, u32*,
/// u32)` of the StreamManager — `thiscall`, callee pops 0x14; returns the
/// id of the stream. `LoadStream` (`0x008139D0`) calls it with its name, its
/// priority (32768 by default) and zeros.
pub const STREAM_REQUEST: u32 = 0x0040_3A50;
/// Priority `LoadStream` gives when its attribute does not (`0x00E44690`).
pub const STREAM_PRIORITY: f32 = 32_768.0;
/// `u32 IdOf(this, const char* name, u32 0)` — `thiscall`, callee pops 8.
pub const STREAM_ID_OF: u32 = 0x0040_5900;
/// `Record* RecordOf(this, u32 id)` — `thiscall`, callee pops 4.
pub const STREAM_RECORD_OF: u32 = 0x0040_25A0;
/// `Unload(this, Record*)` — `thiscall`, callee pops 4; what
/// `UnloadStream` calls (`0x00813BFB`).
pub const STREAM_UNLOAD: u32 = 0x0040_4C40;
/// State of a stream record; 3 — loaded (`0x00813C4A`).
pub const STREAM_RECORD_STATE: u32 = 0x24;
/// The stream whose objects the game is making now (`StreamManager+0x84`,
/// `0x00446E9D`); 0 between loads.
pub const STREAM_LOADING: u32 = 0x84;
/// The families (pointer): `+0x24` list, `+0x28` count; a family's name
/// hash at `+0x54` (`0x008C74D0`).
pub const FAMILIES: u32 = 0x0112_9904;
pub const FAMILIES_LIST: u32 = 0x24;
pub const FAMILIES_COUNT: u32 = 0x28;
pub const FAMILY_NAME: u32 = 0x54;
/// Hash of `corleone`, the player's family (`0x0093B10E`, `0x008C09E5`).
pub const PLAYER_FAMILY: u32 = 0x0637_B907;
/// A family's money (`f32`, clamped to 0 and up, `0x008C09F2`) and its
/// books (pointer; income by category `+0xA4`, their count `+0xD0`,
/// `0x0093B126`).
pub const FAMILY_CASH: u32 = 0x100;
pub const FAMILY_BOOKS: u32 = 0x230;
pub const BOOKS_CATEGORIES: u32 = 0xA4;
pub const BOOKS_CATEGORY_COUNT: u32 = 0xD0;
/// `f32 AddMoney(this, f32 amount, u32 category)` of a family —
/// `thiscall`, callee pops 8, result in `ST0`: the call of the game's
/// rewards (`0x007DD518`, `0x007E787A`); for the player's family it also
/// updates the counter on screen (`0x008BCAF0`).
pub const FAMILY_ADD_MONEY: u32 = 0x008C_09A0;
/// The category the module books its money under (5, as `0x007E787A`).
pub const MONEY_CATEGORY: u32 = 5;
/// The player's crew (pointer): seven places of 0x24 bytes from `+0x18`
/// (`0x0090B0A0`): `+0` flags (bit 0 open, bit 1 taken), `+4` rank asked,
/// `+8` handle of the member (the member is the handle − 0x48,
/// `0x0090A5B0`), `+0x10` specialties (`0x0090A5C5`).
pub const CREW: u32 = 0x0112_989C;
pub const CREW_SLOTS: u32 = 0x18;
pub const CREW_SLOT_SIZE: u32 = 0x24;
pub const CREW_SLOT_COUNT: u32 = 7;
/// A member's rank (`0x0079179B`).
pub const MEMBER_RANK: u32 = 0xD0;
/// The checkpoint manager (pointer): `+0x1C` current checkpoint (its
/// number `+0x74`, `0x008FC6E0`); `+0x20` list of the checkpoints of the
/// loaded streams, `+0x24` count (read on the stand).
pub const CHECKPOINTS: u32 = 0x0112_99C4;
pub const CHECKPOINT_CURRENT: u32 = 0x1C;
pub const CHECKPOINT_LIST: u32 = 0x20;
pub const CHECKPOINT_COUNT: u32 = 0x24;
pub const CHECKPOINT_NUMBER: u32 = 0x74;
pub const CHECKPOINT_CHAPTER: u32 = 0x70;
/// Vtable of `Checkpoint` objects: the module takes only these from the
/// list.
pub const CHECKPOINT_VTABLE: u32 = 0x00D8_1474;
/// The variables of the story (pointer, `0x0046A641`): `+0x20` room,
/// `+0x24` entries of 0x14 bytes (`+0` record hash, `+4` sdbm of the name,
/// `+8` value, `+0xE` kind), `+0x28` count.
pub const VARIABLES: u32 = 0x0122_3428;
pub const VARIABLES_ROOM: u32 = 0x20;
pub const VARIABLES_ENTRIES: u32 = 0x24;
pub const VARIABLES_COUNT: u32 = 0x28;
pub const VARIABLE_SIZE: u32 = 0x14;
/// `Changed(manager, index)` — `stdcall`, callee pops 8: wakes those who
/// watch the variable (`VariableWatcher`); Lua `VariableSet` and
/// `VariableOperator` call it after they write the value.
pub const VARIABLE_CHANGED: u32 = 0x0044_2240;

// --- Files the game opens (stage 46) -----------------------------------------

/// Import slot of `CreateFileA` (`KERNEL32`).
pub const IAT_CREATE_FILE_A: u32 = 0x00D5_5120;
/// Import slot of `CreateFileW`.
pub const IAT_CREATE_FILE_W: u32 = 0x00D5_5254;
/// Import slot of `GetFileAttributesA`.
pub const IAT_GET_FILE_ATTRIBUTES_A: u32 = 0x00D5_528C;
/// Every `call [0x00D55120]` (`FF 15`, six bytes) of the code: the file
/// class of the game (`0x00ABD6E0`, vtable `0x00D9AFC0`) and the C library.
/// The module does not hook the import slots: the ASI loader puts its own
/// functions into the slots of `CreateFileA` and `CreateFileW` while it
/// loads the modules and puts the old values back afterwards (seen on the
/// stand: a slot set from `DllMain` held `kernel32` again). It changes
/// these instructions into `call hook; nop`; the hook calls what the slot
/// holds at that moment.
pub const CREATE_FILE_A_CALLS: [u32; 4] = [0x00AB_D73D, 0x00BC_C4DD, 0x00BC_FC1E, 0x00BC_FC3D];
/// `mov edi, [0x00D55120]` (`8B 3D`, six bytes; the C library's open calls
/// `edi` later): becomes `mov edi, hook; nop`.
pub const CREATE_FILE_A_LOADS: [u32; 1] = [0x00BC_C18C];
/// Every `call [0x00D55254]`: the open of the game's file system
/// (`0x00AC0BDF` in `0x00AC0AD0`: a path in UTF-8 under the root of the
/// game — every stream, table of contents, archive and `cmd.txt`, as the
/// module's log shows), the open `0x00ACF580`, profiles (`0x006987C0`,
/// `0x00699C40`) and the C library.
pub const CREATE_FILE_W_CALLS: [u32; 6] = [
    0x0069_87FA,
    0x0069_88FD,
    0x0069_9C59,
    0x00AC_0BDF,
    0x00AC_F5C8,
    0x00BC_45A1,
];
/// `mov edi, [0x00D55254]` of the C library.
pub const CREATE_FILE_W_LOADS: [u32; 1] = [0x00BC_424F];
/// The only `call [0x00D5528C]` (a walk of a folder, `0x00C724C0`).
pub const GET_FILE_ATTRIBUTES_A_CALLS: [u32; 1] = [0x00C7_2505];

// --- Editing the world while the game runs (stage 47) -------------------------

/// Vtable of `Entity` (constructor `0x0046E6B0`). Placed objects of most
/// classes keep its `SetMatrix`; the module moves and hides only objects
/// whose vtable holds exactly that one (people, cars and the player have
/// their own).
pub const ENTITY_VTABLE: u32 = 0x00E3_2858;
/// Slot `+0x28`: `SetMatrix(this, const Matrix*)` (`0x00470E30`,
/// `thiscall`, callee pops 4; the matrix aligned on 16 — `movaps`): the
/// lengths of the rows go to the scale `+0x134..+0x13C`, the matrix to the
/// local matrix of its node (`+0x90`, matrix `+0xD0`), the node's world
/// matrix is made again (`0x006101B0`), then `+0x68` (`0x004703C0`) puts the
/// model's instance into the list of moved models (`0x01205488`, its parts
/// follow in `0x00442B70`), sends the new matrix to the renderer (command
/// `0x0110BA6C`, needs the frame's command buffer) and tells the object's
/// spatial part (`+0x58`, `+0x28(2)`). A fixed or keyframed collision body
/// does not follow (`0x004B6C20` moves only dynamic ones, and the other
/// way: body to object).
pub const ENTITY_SET_MATRIX_SLOT: u32 = 0x28;
pub const ENTITY_SET_MATRIX: u32 = 0x0047_0E30;
/// `SetVisible(this, bool)` of `Entity` (`0x00471DB0`, `thiscall`, callee
/// pops 4): the renderer command `0x0110BA94` shows or hides the object's
/// render instance (`+0x54`, when `+0x164` has one) — what the game's own
/// hide (`0x008B9020`) does when it keeps the object active.
pub const ENTITY_SET_VISIBLE: u32 = 0x0047_1DB0;
/// The count of deactivations (byte; the constructor sets 1, the game's
/// activation of a placed object makes it 0; `0x00470460`, `0x00470490`).
/// The module only reads it: taking an object out of the world and back
/// (`0x00471EB0`, `0x00471DF0`) stops and starts the state machine of its
/// metamodel (`0x004A6FA0`, `0x004A6F30`) and all its parts.
pub const ENTITY_INACTIVE: u32 = 0x161;
/// The instance of the object's metamodel (parts, collision), or 0.
pub const ENTITY_MODEL: u32 = 0x130;
/// Parent of the object's node (`+0x90 + 0x80`): 0 for an object placed in
/// the world, whose local matrix is its world matrix.
pub const ENTITY_PARENT: u32 = 0x110;
/// Parts of a model instance (`0x004A4B10`): `+0x68` array of 16-byte
/// entries (`+0` the part, `+4` u16 flags — bit 1: the instance activated
/// it), `+0x6C` their number.
pub const MODEL_PARTS: u32 = 0x68;
pub const MODEL_PART_COUNT: u32 = 0x6C;
pub const MODEL_PART_SIZE: u32 = 0x10;
pub const MODEL_PART_ACTIVE: u16 = 0x2;
/// Slot `+8` of every `CollisionHavok4Part` vtable (the plain one
/// `0x00E358B8` and those of destructibles `0x00D7C188`, `0x00D7C240`,
/// `0x00D7C488`): `0x004B6810`, "has a body". The module knows a collision
/// part by it.
pub const COLLISION_PART_MARKER: u32 = 0x004B_6810;
/// A collision part's flags (byte `+0x28`): bit 0 — its bodies are in the
/// physical world.
pub const COLLISION_PART_FLAGS: u32 = 0x28;
/// Bodies of a collision part out of the world (`0x004B66A0`, `thiscall`
/// without arguments; nothing when bit 0 is clear) and into it at the
/// object's matrix (`0x004B6330`; nothing when bit 0 is set): what every
/// collision part's deactivation and activation run.
pub const COLLISION_REMOVE: u32 = 0x004B_66A0;
pub const COLLISION_ADD: u32 = 0x004B_6330;

// --- The profile of the game (stage 58) --------------------------------------

/// The game's count of frames (`u32`): `0x0068BAF0`, the start of a frame,
/// adds 1 to it first and puts it into the frame's command buffer.
pub const GAME_FRAME: u32 = 0x0112_9A8C;
/// `call 0x0060D8B0` in `0x0040DF60`, the callback the render thread runs
/// at the end of a frame (its address stands at `0x0040E068` and
/// `0x0040E816`): between two readings of the performance counter into
/// `*0x01223380 + 0xA8` and `+0xB0` it presents the frame. The module
/// points this call at its own function, which takes the time before and
/// after (`E8 rel32`, five bytes).
pub const PRESENT_CALL: u32 = 0x0040_DFA2;
/// The present: `cdecl (char, int)`, two pushed arguments, the caller pops
/// them (`add esp, 8`); it runs the game's limiter `0x00608CA0` and
/// `IDirect3DDevice9::Present`. Also called from `0x00608FD5` and
/// `0x009CA969` (not measured).
pub const PRESENT_CALLEE: u32 = 0x0060_D8B0;
/// Import slot of `ReadFile` (`KERNEL32`).
pub const IAT_READ_FILE: u32 = 0x00D5_5268;
/// Every `call [0x00D55268]` (`FF 15`, six bytes) of the code: the read of
/// `0x00ACEFC0`, of the file class (`0x00ABD7D0`, slot `+0x1C` of its
/// vtable `0x00D9AFC0`), `0x00ABEC10`, the C library (`0x00BB684D`,
/// `0x00BB6905`, `0x00BB6B31`) and a profile file (`0x006987C0`). Like the
/// calls of `CreateFileA` (stage 46) they become `call hook; nop`; the
/// hook calls what the slot holds then. The only other use of the slot,
/// the thunk `jmp [0x00D55268]` at `0x00B9608C`, is called by nothing.
pub const READ_FILE_CALLS: [u32; 7] = [
    0x00AC_EFE0,
    0x00AB_D7E8,
    0x00AB_EC29,
    0x00BB_684D,
    0x00BB_6905,
    0x00BB_6B31,
    0x0069_8947,
];
/// `mov edi, [0x00D55268]` of `0x00697ED0` (a read of a profile file that
/// calls `edi` afterwards): becomes `mov edi, hook; nop`.
pub const READ_FILE_LOADS: [u32; 1] = [0x0069_7F12];
// --- Resources put into streams in memory (stage 100) -------------------------

/// The read of the game's file device (`0x00ABEC10`): `ReadFile(handle,
/// buffer, length, &read, NULL)` on a record `{handle, ?, position: u64}`
/// — synchronous, no `OVERLAPPED`. Every stream, table of contents and
/// archive the file system `0x00AC0AD0` opened is read here. One of
/// [`READ_FILE_CALLS`]: the hook of the profile (stage 58) asks
/// the resources first.
pub const DEVICE_READ_CALL: u32 = 0x00AB_EC29;
/// Import slot of `SetFilePointerEx`.
pub const IAT_SET_FILE_POINTER_EX: u32 = 0x00D5_5124;
/// `call [0x00D55124]` in the seek of the file device (`0x00ABEC40`):
/// `SetFilePointerEx(handle, position, &new, FILE_BEGIN)`, skipped when
/// the record already stands there. Becomes `call hook; nop`. The other
/// calls of the slot (`0x00ABD845`, `0x00ABD89A` of the file class,
/// `0x00ABECE1` of the truncation) are left alone: the game does not use
/// them on streams.
pub const DEVICE_SEEK_CALL: u32 = 0x00AB_EC64;
/// Import slot of `SetFilePointer`.
pub const IAT_SET_FILE_POINTER: u32 = 0x00D5_525C;
/// `call [0x00D5525C]` in the same seek, after `SetFilePointerEx` failed:
/// `SetFilePointer(handle, 0, NULL, FILE_CURRENT)` asks where the file
/// stands.
pub const DEVICE_TELL_CALL: u32 = 0x00AB_EC78;
/// Import slot of `GetFileSizeEx`.
pub const IAT_GET_FILE_SIZE_EX: u32 = 0x00D5_5128;
/// `call [0x00D55128]` in the size of the file device (`0x00ABECA0`).
pub const DEVICE_SIZE_CALL: u32 = 0x00AB_ECAE;
/// Import slot of `CloseHandle`.
pub const IAT_CLOSE_HANDLE: u32 = 0x00D5_5264;
/// `call [0x00D55264]` in the close of the file device (`0x00ABEBE0`): the
/// module forgets the handle there. The other 62 uses of the slot close
/// threads, events and files of other code and are left alone.
pub const DEVICE_CLOSE_CALL: u32 = 0x00AB_EBE8;
/// The instructions stage 100 patches (six bytes each, `FF 15 slot`).
pub const DEVICE_CALLS: [u32; 4] = [
    DEVICE_SEEK_CALL,
    DEVICE_TELL_CALL,
    DEVICE_SIZE_CALL,
    DEVICE_CLOSE_CALL,
];
/// Pointer to the table of loaded resources: `{buckets: *mut *mut Record,
/// count: u32}` (`0x00421170` finds a record by its GUID, `0x00421550`
/// puts one in). A record: `+0` reference count, `+6` flags (`u16`),
/// `+8` data, `+0xC` size, `+0x10` allocator, `+0x1C` the four ids,
/// `+0x2C` the next record of the bucket (`0x00421470` fills it).
pub const RESOURCE_TABLE: u32 = 0x0120_53AC;
/// Offsets in a record of that table.
pub const RESOURCE_REFS: u32 = 0x00;
pub const RESOURCE_FLAGS: u32 = 0x06;
pub const RESOURCE_DATA: u32 = 0x08;
pub const RESOURCE_SIZE: u32 = 0x0C;
pub const RESOURCE_IDS: u32 = 0x1C;
pub const RESOURCE_NEXT: u32 = 0x2C;

/// Ticks of the simulation per second (`f32`; `0x0040A20C` divides by it).
pub const SIM_HZ: u32 = 0x0110_AE4C;
/// Whether the simulation takes fixed steps (byte; set by `0x0067C130`,
/// read by `0x00409D87`).
pub const FIXED_STEP: u32 = 0x0110_AE75;
/// Vertical sync of the renderer (byte; set by `0x0060E680`, read by
/// `0x0060E690`).
pub const VSYNC: u32 = 0x00F1_5A39;
/// The limiter of the windowed mode (byte): `0x00608CA0` waits only when it
/// is set (`0x00608CAC`).
pub const WINDOWED_LIMITER: u32 = 0x0120_575A;
/// Width and height of the back buffer (`u16`, read by `0x00607999`).
pub const BACK_BUFFER_WIDTH: u32 = 0x0120_58B8;
pub const BACK_BUFFER_HEIGHT: u32 = 0x0120_58BC;

// --- "Show in the game" (protocol 10) ------------------------------------------

/// `IDirect3DDevice9*`.
pub const D3D_DEVICE: u32 = 0x0120_5750;
/// The general allocator of the engine: vtable `+0` allocate `(size, {2,
/// alignment, 0})`, `+4` free `(pointer, size)`, both `thiscall`.
pub const GAME_ALLOCATOR: u32 = 0x0120_5868;
/// A command buffer: write cursor `+0x14`, read cursor `+0x18`. The render
/// thread takes a pointer from it, calls the function that pointer points
/// to as `cdecl (buffer, pointer + 4)` (`0x00485C44`), and the function
/// takes its arguments at the read cursor.
pub const COMMANDS_WRITE: u32 = 0x14;
pub const COMMANDS_READ: u32 = 0x18;
/// The Direct3D texture of an entry of [`TEXTURE_TABLE`].
pub const TEXTURE_D3D: u32 = 0x14;
/// Table of Direct3D formats by the index of an entry's `+8`.
pub const TEXTURE_FORMATS: u32 = 0x00F1_5860;
/// `Unbind(handle, 1)` (`cdecl`): the samplers and targets that hold the
/// texture let go of it (`0x006065F0`, before the game frees one).
pub const TEXTURE_UNBIND: u32 = 0x0060_64B0;

/// Materials by name hash: 8192 buckets by `hash & 0x1FFF`; a node: `+0`
/// references, `+8` the material, `+0xC` the hash, `+0x10` the next.
pub const MATERIAL_TABLE: u32 = 0x0120_54AC;
pub const MATERIAL_NODE_OBJECT: u32 = 0x08;
pub const MATERIAL_NODE_HASH: u32 = 0x0C;
pub const MATERIAL_NODE_NEXT: u32 = 0x10;
/// Builds a material from the resource in `EDI`, the object in `EAX`: a
/// header of 0x60 bytes, its parameters (0x20 bytes each: name hash `+0`,
/// kind `+0xC`, value or its address `+0x10`; kind 6 a texture handle) and
/// their values in one block of [`GAME_ALLOCATOR`].
pub const MATERIAL_BUILD: u32 = 0x0049_D4B0;
/// Lets go of the textures of a material's parameters (`cdecl`).
pub const MATERIAL_DROP: u32 = 0x0049_D7A0;
/// Header of a material: count of parameters, their address.
pub const MATERIAL_SIZE: u32 = 0x60;
pub const MATERIAL_PARAM_COUNT: u32 = 0x48;
pub const MATERIAL_PARAMS: u32 = 0x4C;

/// Lists of SimGroups in the SimManager, head and tail each: objects being
/// made, being taken out, all made, switched off (`0x00447500`,
/// `0x004470C0`).
pub const SIM_GROUPS_MAKING: u32 = 0x90;
pub const SIM_GROUPS_REMOVING: u32 = 0x98;
pub const SIM_GROUPS_ALIVE: u32 = 0xA0;
pub const SIM_GROUPS_OFF: u32 = 0xA8;
/// Stream number whose objects are being made (`0x0044769B`).
pub const SIM_STREAM_NOW: u32 = 0x44;
/// While `iMsgPostSpawnInitialize` goes to new objects: 1 (byte), then the
/// stream number (`0x00445B05`).
pub const SIM_WAKING: u32 = 0x3C;
/// Hash of `iMsgPostSpawnInitialize` (`0x00445B0E`).
pub const POST_SPAWN_HASH: u32 = 0x0120_E93C;
/// A group is the image of its `simgroup` resource (`0x00448140`): next
/// `+0`, previous `+4`, hash, count of objects, count made, address of the
/// table of object records, stream number.
pub const GROUP_HASH: u32 = 0x10;
pub const GROUP_COUNT: u32 = 0x18;
pub const GROUP_MADE: u32 = 0x1C;
pub const GROUP_TABLE: u32 = 0x28;
pub const GROUP_STREAM: u32 = 0x2C;
/// First object made from an object record (the next at `+0x10` of the
/// object, `0x004467C0`).
pub const RECORD_OBJECTS: u32 = 0x14;
/// Takes the objects of every group in [`SIM_GROUPS_REMOVING`] out of the
/// game and moves the groups to [`SIM_GROUPS_OFF`]: `stdcall (SimManager)`.
pub const GROUPS_REMOVE: u32 = 0x0044_70C0;
/// Makes the object of the record in `ESI`: `stdcall (SimManager, stream
/// number, flag)`.
pub const GROUP_MAKE_OBJECT: u32 = 0x0044_6F80;
/// Object of a loaded `lua` resource (`+0x14` of its record): its bytes and
/// their count, read at every run (`0x004CB0C0`).
pub const SCRIPT_DATA: u32 = 0x08;
pub const SCRIPT_SIZE: u32 = 0x0C;
/// The object a handler made of a resource, in its record; its allocator.
pub const RESOURCE_OBJECT: u32 = 0x14;
pub const RESOURCE_ALLOCATOR: u32 = 0x10;
/// Pointer to the manager of texts: the loaded string tables `+0x30`,
/// their count `+0x34`; the last loaded one is asked first (`0x006039D0`).
/// A table: `+4` its image, `+0xC` the bytes of the resource.
pub const TEXT_MANAGER: u32 = 0x0122_34A4;
pub const TEXT_TABLES: u32 = 0x30;
pub const TEXT_TABLES_COUNT: u32 = 0x34;
pub const TEXT_TABLE_IMAGE: u32 = 0x04;
pub const TEXT_TABLE_DATA: u32 = 0x0C;
/// The image of a string table (`lh2`, relocated by `0x00605C20`): count of
/// texts, of languages, address of the sorted hashes, address of the texts'
/// addresses in the language in use.
pub const TEXT_COUNT: u32 = 0x10;
pub const TEXT_LANGUAGES: u32 = 0x14;
pub const TEXT_HASHES: u32 = 0x18;
pub const TEXT_ADDRESSES: u32 = 0x1C;
/// The image of a loaded `mesh` is the model itself (`+0x14` of the record
/// of its resource). Makes its pointers addresses, creates its buffers and
/// takes the materials of its draw records: the image in `ESI`, `+0xC` its
/// size, `+0x9C` the bytes of its `meshvolatile`.
pub const MESH_OPEN: u32 = 0x0045_A2B0;
/// Lets the render thread release the buffers of the mesh in `ESI`.
pub const MESH_DROP_BUFFERS: u32 = 0x0045_A7C0;
/// What the render thread keeps by the handles of the game thread
/// (live-link.md §12.2): a pointer to the object with the map at `+8`; in
/// the map the buckets are at `+4`, their number at `+8`, a node is the
/// handle, the object, the next node. Only the render thread changes it.
pub const RENDER_OBJECTS: u32 = 0x0122_3398;
/// Table of the object there that draws a copy of a mesh of its own (made by
/// `0x0049CE30`, taken down by `0x0049CDF0`), and the place of the copy.
pub const COPY_PART_VTABLE: u32 = 0x00E3_5238;
pub const COPY_PART_MESH: u32 = 0xA0;
/// In such a part: bit 0 — it is drawn.
pub const COPY_PART_FLAGS: u32 = 0xB2;
/// The object of the render thread a part belongs to, in the records of the
/// copy; in the object: its parts, their number, bit 1 — its records stand
/// in the draw lists.
pub const RECORD_OBJECT: u32 = 0x5C;
pub const RENDER_OBJECT_PARTS: u32 = 0x8C;
pub const RENDER_OBJECT_PART_COUNT: u32 = 0x90;
pub const RENDER_OBJECT_FLAGS: u32 = 0xAC;
/// The draw lists: a pointer to the object with their address at `+4`.
/// `stdcall(lists, mesh)` takes the records of a mesh out of them.
pub const DRAW_LISTS: u32 = 0x0122_33A8;
pub const DRAW_LISTS_REMOVE: u32 = 0x0042_D2C0;
/// Puts a part (`ESI`) of an object (`EDI`) into them, `ret 4`: the bounds
/// of the object, which `0x0049FEB0` writes (`EDX` the object, `ECX` where).
pub const DRAW_LISTS_ADD: u32 = 0x0049_EF30;
pub const RENDER_OBJECT_BOUNDS: u32 = 0x0049_FEB0;
/// The handler of messages of an object that runs a script
/// (`LuaAudioScript`): start message (`+0x18` of the listener), stop message
/// (`+0x20`).
pub const SCRIPT_HANDLER: u32 = 0x0048_0D40;
/// Runs the script of the object in `ESI`, then its `startup`.
pub const SCRIPT_START: u32 = 0x0048_0D90;
/// The Lua state in such an object: `0` until its script was started.
pub const SCRIPT_STATE: u32 = 0x80;
/// The name of the script in such an object, as `RegisterScriptName` set it.
pub const SCRIPT_NAME: u32 = 0x84;
pub const SCRIPT_NAME_SIZE: usize = 0x40;
