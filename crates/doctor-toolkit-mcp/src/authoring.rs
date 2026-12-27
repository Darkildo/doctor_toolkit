//! Routers of the tools that bring the MCP server level with the editor
//! (stage 104, packages B, D, E and G): what the wizards do, sound and
//! animation data, resources and projects, runs without the game, and the
//! meaning of what the mouse does in the level view. [`Server::new`] adds
//! them by the flags of the server, as its other routers.

use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::{ErrorData, tool, tool_router};

use crate::server::Server;
use crate::tools;

#[tool_router(router = authoring_read_router, vis = "pub(crate)")]
impl Server {
    #[tool(
        description = "Game parameters of the curated list (damage, health, prices, police \
                       heat, ...): each is an attribute of some SimGroup objects, with its \
                       current values, kind and bounds. Filter by `category` or text; `id` \
                       shows one with the value of every object. set_tunables changes them.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn tunables(
        &self,
        params: Parameters<tools::wizards::TunablesParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("tunables", move |k| tools::wizards::tunables(k, params.0))
            .await
    }

    #[tool(
        description = "Check the missions made by mission_create (or one of your own, by the start of \
                       its messages): whether every goal can be done, the mission ends and fails, \
                       texts and markers are there, and what a save loaded in the middle does. \
                       Plays the logic without the game. Findings say what is not verified in the \
                       running game. Without missions the answer is an example description.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn mission_check(
        &self,
        params: Parameters<tools::mission::MissionCheckParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("mission_check", move |k| {
            tools::mission::mission_check(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Run the logic of a scope without the game: the objects of a mission, a stream \
                       or a SimGroup on the model of the game's classes — messages, variables, \
                       timers, Lua scripts. `events` are the inputs (load, send:MSG, enter:OBJ, \
                       var:NAME=N, wait:SECONDS); the answer is the journal in pages with why the run \
                       stopped. `actors` lists the objects and which are black boxes; `reactions` say \
                       what a black box sends. Repeatable: the same call gives the same journal.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn logic_run(
        &self,
        params: Parameters<tools::runs::LogicRunParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("logic_run", move |k| tools::runs::logic_run(k, params.0))
            .await
    }

    #[tool(
        description = "How much of a mission's logic logic_run plays: objects modelled, partly modelled (with what \
                       is left out) and skipped, and the messages only skipped objects send — there a \
                       run stops short of the game. Without `scope`: a row for every mission.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn logic_coverage(
        &self,
        params: Parameters<tools::logic_debug::LogicCoverageParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("logic_coverage", move |k| {
            tools::logic_debug::logic_coverage(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Record what the running game does — messages with senders, variables, checkpoints, \
                       streams — for some seconds into a trace file in the workspace folder, to \
                       compare with a run (logic_compare) or ask (logic_why). Nothing in the game \
                       changes.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn live_record(
        &self,
        params: Parameters<tools::logic_debug::LiveRecordParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("live_record", move |k| {
            tools::logic_debug::live_record(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Compare a trace of the game (live_record) with a run of the same logic without the \
                       game: the first divergence, messages only in one of them, variables that differ. \
                       Messages of other logic are left out; what the run cannot know (the player in a \
                       volume, chance, skipped objects) is given to it from the trace and listed.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn logic_compare(
        &self,
        params: Parameters<tools::logic_debug::LogicCompareParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("logic_compare", move |k| {
            tools::logic_debug::logic_compare(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Why a mission stands: what every goal waits for — a message, who may send it and what \
                       holds each back (a condition, variable, volume nobody entered, timer, object \
                       switched off or used up, stream not loaded) — from the state of a run after \
                       `events`, of a `trace`, or of the running game (`live`).",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn logic_why(
        &self,
        params: Parameters<tools::logic_debug::LogicWhyParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("logic_why", move |k| {
            tools::logic_debug::logic_why(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Try a script on a stand-in for the game: a script graph (compiled first), Lua \
                       source or a file. It is loaded and started, then `steps` happen in order \
                       (send:MESSAGE, wait:SECONDS, var:NAME=NUMBER, player:X,Y,Z, relay:FROM=TO, \
                       stop); the answer is what the script did — messages sent, variables set, game \
                       functions called, timers, prints, errors.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn script_run(
        &self,
        params: Parameters<tools::runs::ScriptRunParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("script_run", move |k| tools::runs::script_run(k, params.0))
            .await
    }

    #[tool(
        description = "Look into a save file of the game (read only): the summary (name, city, play \
                       time, checksums, chunks) and the decoded content of chunks — story variables, \
                       money, families, buildings, crew, inventory. A folder lists its saves.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn save_info(
        &self,
        params: Parameters<tools::runs::SaveInfoParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("save_info", move |k| tools::runs::save_info(k, params.0))
            .await
    }

    #[tool(
        description = "Write the resources of streams as files in common formats (PNG, glTF, JSON, \
                       Lua, WAV) with a manifest, into a folder of the output folder (--output-dir): \
                       <folder>/<stream>/<type>/<name>.<ext>. Edit the files and `pack` records the \
                       changed ones in the workspace. Nothing in the game or the workspace changes.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn unpack(
        &self,
        params: Parameters<tools::files::UnpackParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("unpack", move |k| tools::files::unpack(k, params.0))
            .await
    }

    #[tool(
        description = "Make a mod project in a folder of the output folder (--output-dir) from \
                       streams of the game, or from what the workspace changes (the resources it \
                       replaces and adds, the streams it creates): every resource becomes a source \
                       file under src/, equal resources of several streams go to shared/ once. \
                       With logic: all game logic, scripts, texts and scene/dialogue sources. \
                       Without a selection: an empty project with a \
                       workspace of its own. Nothing in the game or the workspace changes.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn project_new(
        &self,
        params: Parameters<tools::files::ProjectNewParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("project_new", move |k| {
            tools::files::project_new(k, params.0)
        })
        .await
    }

    #[tool(
        description = "The venues of the strategy game (businesses and rackets): income per day, \
                       guards, crime ring, owner at the start, neighbours. set_venue_economy \
                       changes them.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn venue_economy(
        &self,
        params: Parameters<tools::economy::VenueEconomyParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("venue_economy", move |k| {
            tools::economy::venue_economy(k, params.0)
        })
        .await
    }

    #[tool(
        description = "The world grids of a level: which streams the game loads by the position of \
                       the player. The summary of each grid, and with `cells` every cell — stream, \
                       kind, level of detail, centre, radius, box, the streams it needs. \
                       add_zone_cell adds a cell, remove_zone_cell takes one out.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn zone_cells(
        &self,
        params: Parameters<tools::files::ZoneCellsParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("zone_cells", move |k| tools::files::zone_cells(k, params.0))
            .await
    }

    #[tool(
        description = "The speech tables of the game: the records of the speech event table (cool- \
                       down, rank, flags, priority) with the names of the events, the entries of the \
                       speech banks (file, mix categories, settings, path in the archives), and the \
                       chatter sets — who can say voice lines. set_speech_events and voice_add change \
                       them.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn speech(
        &self,
        params: Parameters<tools::assets::SpeechParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("speech", move |k| tools::assets::speech(k, params.0))
            .await
    }

    #[tool(
        description = "The mixer of the game: the mix categories, bank pools and ducks of the audio \
                       configuration and the list of mixer snapshots; with `name` the channels of one \
                       snapshot (volume, time, low-pass frequency of each category). set_mix changes \
                       them.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn mix(
        &self,
        params: Parameters<tools::assets::MixParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("mix", move |k| tools::assets::mix(k, params.0))
            .await
    }

    #[tool(
        description = "The node graph of an animation bank: its entries by name with the result of \
                       the check; `entry` gives the node tree of one entry as JSON, `save_as` writes \
                       the whole graph into the output folder (the form set_animation_graph reads \
                       back).",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn animation_graph(
        &self,
        params: Parameters<tools::assets::AnimationGraphParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("animation_graph", move |k| {
            tools::assets::animation_graph(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Capture a PNG of level zones through the editor, including workspace edits. Select a group from level_objects, choose camera and view layers or sample an interpolated camera path. dry_run validates the shot without opening the renderer.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn level_view(
        &self,
        params: Parameters<tools::view::LevelViewParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("level_view", move |k| tools::view::level_view(k, params.0))
            .await
    }

    #[tool(
        description = "Where the ground is, by the collision of zones (the same world the level view \
                       of the editor builds): the ground straight below a `point` with the object it \
                       belongs to, or the point on the ground a ray hits (`ray_origin`, \
                       `ray_direction`) — where a model dropped along that ray stands. For placing \
                       objects: add_object and move_object take the position, or put on the ground \
                       themselves with `on_ground`.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn ground(
        &self,
        params: Parameters<tools::scene::GroundParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("ground", move |k| tools::scene::ground(k, params.0))
            .await
    }

    #[tool(
        description = "Check a walk from A to B, optionally via waypoints, over the collision of \
                       zones, without the game: a capsule with gravity, steps and slopes, as the Walk \
                       panel of the editor. The answer says whether B was reached, or where the \
                       player got stuck (and on which object) or fell through, with the path walked.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn walk_route(
        &self,
        params: Parameters<tools::scene::WalkRouteParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("walk_route", move |k| tools::scene::walk_route(k, params.0))
            .await
    }

    #[tool(
        description = "Do people get to their places: the characters of a stream (or of a whole city) \
                       against the navigation graphs and the collision. Findings: sent to a post or a \
                       scene point no graph leads to, put into a wall, into the air or under the ground. \
                       With `from` and `to`: whether a way leads from one place to another along the \
                       graphs, how long it is, or why there is none (off the graph, another floor, graphs \
                       that do not join, one way only).",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn check_people(
        &self,
        params: Parameters<tools::people::CheckPeopleParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("check_people", move |k| {
            tools::people::check_people(k, params.0)
        })
        .await
    }

    #[tool(
        description = "A spoken line on one scale of time: length (and loudness) of the voice, the \
                       subtitles of every language with their borders, the time to answer. For a speech \
                       file, a cut-scene, a movie or a whole dialogue. Says what does not fit: a text too \
                       fast to be read, shown past the end of the sound or together with the next, a \
                       recording longer than the one of the game, answers that cannot be read in time. \
                       edit_subtitle moves the borders where the format has them.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn line_times(
        &self,
        params: Parameters<tools::people::LineTimesParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("line_times", move |k| {
            tools::people::line_times(k, params.0)
        })
        .await
    }
}

#[tool_router(router = authoring_edit_router, vis = "pub(crate)")]
impl Server {
    #[tool(
        description = "Change the income, guards, crime ring or owner of a venue (`venue_economy` \
                       lists them), let a new venue take part in the strategy game (`like`), or \
                       take one out (`remove`). One undoable operation. A save keeps the income \
                       and guards of the venues: new numbers show in a new game.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn set_venue_economy(
        &self,
        params: Parameters<tools::economy::SetVenueEconomyParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("set_venue_economy", move |k| {
            tools::economy::set_venue_economy(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Change game parameters of the curated list (`tunables` lists them): a \
                       `value` for every object of the parameter, or `multiply` to scale each \
                       object's own value. Every copy of the attribute changes in one undoable \
                       operation with its diff; `dry_run` only says.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn set_tunables(
        &self,
        params: Parameters<tools::wizards::SetTunablesParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("set_tunables", move |k| {
            tools::wizards::set_tunables(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Make a mission from a description: goals (come to a place, own a business, a \
                       message is sent), texts by language, start, reward, failure, repeat. The \
                       objects, strings and the saved variable are one undoable operation; \
                       `dry_run` only checks and lists. Characters and dialogues are referred to \
                       by GUID and stream, not made.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn mission_create(
        &self,
        params: Parameters<tools::mission::MissionCreateParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("mission_create", move |k| {
            tools::mission::mission_create(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Add a voice line from a recording: the sound goes into the overlay \
                       archive, the speech bank gets its entry, the speaker's chatter set the \
                       line (and the event when it is new), a new event its record in the event \
                       table; subtitles by language. One undoable operation with its diff.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn voice_add(
        &self,
        params: Parameters<tools::wizards::VoiceAddParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("voice_add", move |k| tools::wizards::voice_add(k, params.0))
            .await
    }

    #[tool(
        description = "Add a part of clothes to a parts database: the part with its meshes \
                       (import_model with `name` makes a mesh), a variant made of it, and the \
                       sets that may wear the variant (`only` makes it the one choice of the \
                       slot). One undoable operation with its diff.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn partsdb_add_part(
        &self,
        params: Parameters<tools::wizards::PartsdbAddPartParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("partsdb_add_part", move |k| {
            tools::wizards::partsdb_add_part(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Let sets of a parts database wear an existing variant in a slot; `only` \
                       makes it the only choice of the slot in those sets. One undoable \
                       operation with its diff.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn partsdb_allow(
        &self,
        params: Parameters<tools::wizards::PartsdbAllowParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("partsdb_allow", move |k| {
            tools::wizards::partsdb_allow(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Set float parameters of a material by name (tint colours \
                       `g_TintColor0`..2 and any other number parameter resource_json shows): a \
                       material of the game, or one the workspace added with an imported model. \
                       Every copy of the material (same name hash, any stream) gets the edit, \
                       since the game uses the copy it loads first; `this_stream_only` limits it \
                       to the given resource. One undoable operation with its diff.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn set_material(
        &self,
        params: Parameters<tools::wizards::SetMaterialParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("set_material", move |k| {
            tools::wizards::set_material(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Record the files of an unpacked folder (`unpack`) that changed since in the \
                       workspace: textures, models, strings, logic JSON, Lua, raw data. Unchanged \
                       files are skipped; a changed read-only view, a missing file or a file not in \
                       the manifest is an error and then nothing is recorded. One undoable operation \
                       with its diff; `dry_run` only lists.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn pack(
        &self,
        params: Parameters<tools::files::PackParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("pack", move |k| tools::files::pack(k, params.0))
            .await
    }

    #[tool(
        description = "Write the workspace's version of out-of-sync entries into the source files of \
                       the project (--project), so that the project follows edits made by other \
                       tools; with sources, also write source files for everything the project's \
                       own workspace holds and no entry has yet (added resources, new streams). \
                       The workspace does not change.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn project_pull(
        &self,
        params: Parameters<tools::files::ProjectPullParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("project_pull", move |k| {
            tools::files::project_pull(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Take changes out of the workspace: those whose key is given or contains the \
                       text, or all of them. The resources are as in the game files again. One \
                       undoable operation with its diff (undo brings the changes back).",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn revert(
        &self,
        params: Parameters<tools::files::RevertParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("revert", move |k| tools::files::revert(k, params.0))
            .await
    }

    #[tool(
        description = "Take resources of the game out of it: `apply` then writes their streams \
                       without them, and a mod built of the workspace removes them for its \
                       players. Answers with warnings about what still names them. One undoable \
                       operation with its diff; a resource the workspace itself added is just \
                       dropped.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn remove_resources(
        &self,
        params: Parameters<tools::files::RemoveResourcesParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("remove_resources", move |k| {
            tools::files::remove_resources(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Rebase the changes made on other data than the game gives now: a mod \
                       under them was updated, or the mods of the game are others since the \
                       edits, and a mod built of them would take back what changed. SimGroups, \
                       string tables, the parts database and the world grid are merged by their \
                       operations (those left out are listed by object or string); any other \
                       resource needs `keep` (yours stays) or `take_base` (the game's data). \
                       `check` only lists them. One undoable operation with its diff.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn rebase(
        &self,
        params: Parameters<tools::files::RebaseParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("rebase", move |k| tools::files::rebase(k, params.0))
            .await
    }

    #[tool(
        description = "Take the cell of a stream out of the world grids of a level: the game no \
                       longer loads the stream by the position of the player. One undoable operation \
                       with its diff.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn remove_zone_cell(
        &self,
        params: Parameters<tools::files::RemoveZoneCellParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("remove_zone_cell", move |k| {
            tools::files::remove_zone_cell(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Change the parameters of one sound (emitter) of a sound bank: volume, pitch \
                       and its random spread, velocity, falloff distance, priority, polyphony, flags, \
                       mixer category; remove a variation. resource_json of the bank shows its \
                       emitters. One undoable operation with its diff.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn sbk_edit(
        &self,
        params: Parameters<tools::assets::SbkEditParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("sbk_edit", move |k| tools::assets::sbk_edit(k, params.0))
            .await
    }

    #[tool(
        description = "Add sound files to a sound bank: as new variations of an emitter, or as a new \
                       emitter the game plays by name (`PlayEmx` of scripts, `audio: play` of \
                       animations) with the parameters of an existing one. The files are encoded in \
                       the format of the emitter's sounds. One undoable operation with its diff.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn sound_add(
        &self,
        params: Parameters<tools::assets::SoundAddParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("sound_add", move |k| tools::assets::sound_add(k, params.0))
            .await
    }

    #[tool(
        description = "Add records to the speech event table for events that have none (the common \
                       values of the game), or change cool-down, priority, flags and rank of the \
                       named records. One undoable operation with its diff.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn set_speech_events(
        &self,
        params: Parameters<tools::assets::SetSpeechEvents>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("set_speech_events", move |k| {
            tools::assets::set_speech_events(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Change a channel of a mixer snapshot in every copy of it — volume, low-pass \
                       frequency, times of a mix category (a category the snapshot lacks gets a \
                       channel) — or add a mix category to the audio configuration. One undoable \
                       operation with its diff.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn set_mix(
        &self,
        params: Parameters<tools::assets::SetMixParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("set_mix", move |k| tools::assets::set_mix(k, params.0))
            .await
    }

    #[tool(
        description = "Change a Flash interface file (apx): replace an embedded texture with a PNG or \
                       DDS, the Apt movie with a .apt file, the constant table with a .const file \
                       (export writes these parts), and point `$name` text references of the movie at \
                       other strings. One undoable operation with its diff.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn apx_edit(
        &self,
        params: Parameters<tools::assets::ApxEditParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("apx_edit", move |k| tools::assets::apx_edit(k, params.0))
            .await
    }

    #[tool(
        description = "Import an animation file (glTF, FBX, USD) into an animation bank: replace the \
                       animation of a clip, or `add` a new clip with a named entry that plays it. The \
                       answer says the frames, the bones taken from the file, the rest pose, the \
                       encoding error and sizes. One undoable operation with its diff; `dry_run` only \
                       says.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    async fn import_animation(
        &self,
        params: Parameters<tools::assets::ImportAnimationParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("import_animation", move |k| {
            tools::assets::import_animation(k, params.0)
        })
        .await
    }

    #[tool(
        description = "The events of a clip of an animation bank (sounds, effects, messages at a time \
                       of the clip): show them, or replace the whole list with `events`. One undoable \
                       operation with its diff.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn clip_events(
        &self,
        params: Parameters<tools::assets::ClipEventsParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("clip_events", move |k| {
            tools::assets::clip_events(k, params.0)
        })
        .await
    }

    #[tool(
        description = "Replace the node graph of an animation bank with a graph in JSON (as \
                       animation_graph writes it). The graph is checked first; one with errors is \
                       refused with the list of problems. One undoable operation with its diff.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn set_animation_graph(
        &self,
        params: Parameters<tools::assets::SetAnimationGraphParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("set_animation_graph", move |k| {
            tools::assets::set_animation_graph(k, params.0)
        })
        .await
    }
}

#[tool_router(router = authoring_game_router, vis = "pub(crate)")]
impl Server {
    #[tool(
        description = "Put back the original of every game file the toolkit changed (from its \
                       backups), whoever wrote it: this workspace, others, the mods and their \
                       code, single commands. The edits stay in the workspace, pending, the mods \
                       stay installed. What cannot be put back is in `not_restored`. Refused while \
                       the game runs.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    async fn restore_originals(
        &self,
        params: Parameters<tools::files::RestoreOriginalsParams>,
    ) -> Result<CallToolResult, ErrorData> {
        self.run("restore_originals", move |k| {
            tools::files::restore_originals(k, params.0)
        })
        .await
    }
}
