"""Type stubs of the extension module `doctor_toolkit._native`.

Resource keys are strings `stream:type:ids`, e.g.
`gf2/frontend:tg4h:00000000.4802e0a7.f3d257db.9cf57f36`; every argument named
`key` also accepts a `Resource`. A resource type is a tag (`"tg4h"`), a
hexadecimal id (`"0xcdb9d42b"`) or an int.
"""

import os
from pathlib import Path
from typing import Any, Iterator, Mapping, Optional, Sequence, Tuple, Union

from .params import (
    AllowVariant,
    BoneChoice,
    CarSpec,
    CharacterSpec,
    DialogueEdit,
    DialogueScript,
    DialogueStart,
    MissionSpec,
    ModRelations,
    NativeModules,
    NewPart,
    Placement,
    StateEdit,
    VenueEconomy,
)

__version__: str

StrPath = Union[str, "os.PathLike[str]"]
Key = Union[str, "Resource"]
TypeSpec = Union[str, int]
Json = Any
# One name or several.
Names = Union[str, Sequence[str]]
Point = Sequence[float]

# ------------------------------------------------------------------ errors

class DoctorToolkitError(Exception):
    """Base class of every error raised by the library."""

class FormatError(DoctorToolkitError):
    """Malformed or unsupported data: bad magic, unexpected end, unknown version, RefPack."""

class InvalidArgumentError(DoctorToolkitError):
    """An argument the operation cannot honour, e.g. a refused write."""

class ModError(DoctorToolkitError):
    """A malformed mod package, or a mod operation that cannot be carried out safely."""

class IoError(DoctorToolkitError):
    """An operating system error on a file; the message names the path."""

class LuaSyntaxError(InvalidArgumentError):
    """A syntax error in Lua source; `args` is `(message, line)`."""

# ----------------------------------------------------------------- helpers

def sdbm(data: Union[str, bytes]) -> int:
    """SDBM hash: type tags, memory policies, lower-case SimGroup class names."""

def crc32(data: Union[str, bytes]) -> int:
    """CRC-32 (IEEE): lower-case material and shader names."""

def fnv1a(data: Union[str, bytes]) -> int:
    """32-bit FNV-1a."""

def hash_all(text: str) -> dict[str, int]:
    """`text` under every known hash function, by function name."""

def type_id(tag: TypeSpec) -> int:
    """The type id of a tag, a hexadecimal id or an int."""

def type_name(type_id: int) -> str:
    """The tag of a type id, or the id in hexadecimal."""

def lookup(hash: int) -> list[Tuple[str, str]]:
    """Names of a hash from the builtin name lists, as `(name, origin)`."""

def parse_key(key: str) -> dict[str, Any]:
    """`stream`, `type`, `type_id`, `ids` of a resource key."""

def decode(type: TypeSpec, data: bytes) -> Any:
    """Parses resource data without a game (see `Resource.parse`)."""

def sound_from_snu(data: bytes) -> "Sound":
    """The sound of a `.snu` file."""

def sound_bank(data: bytes) -> dict[str, Any]:
    """The structure of an `sbk` bank: `emitters` (with `name`, `track`,
    `instrument_index`), `instruments` with `tones`, the lookup tables,
    `samples` (format and size) and `problems`."""

def navigation_graph(data: bytes) -> dict[str, Any]:
    """A navigation graph (`graph`) as a dict, the JSON form of `graph-export`:
    `nodes` with `links` and `neighbour_links`, `neighbours`, properties,
    `visibility`, `precomputed_paths`, `rtree`; a summary under `info`."""

def navigation_graph_bytes(graph: dict[str, Any]) -> bytes:
    """Resource data of a navigation graph from a dict as `navigation_graph`
    gives it; link lengths, R-tree and paths follow edited positions and links."""

def lua_decompile(data: bytes) -> dict[str, Any]:
    """Decompiles a `lua` chunk: `source`, `round_trip` (`"identical"`, `"same_code"`,
    `"different"`), `detail` and `errors` (functions that could not be decompiled)."""

def lua_compile(source: str, chunk_name: str = "=script", number_size: int = 4) -> bytes:
    """Compiles Lua 5.0 source to a chunk (4-byte float numbers as in the game).
    Raises `LuaSyntaxError` with the line of the error."""

def lua_listing(data: bytes) -> str:
    """The instructions of a chunk as text."""

def logic_graph(
    game: "Game",
    scope: str,
    hubs: bool = True,
    all: bool = False,
    original: bool = False,
    workspace: Optional["Workspace"] = None,
) -> dict[str, Any]:
    """The logic graph of a scope (`mission:<name>`, `checkpoint:<n>`,
    `stream:<stream>`, `group:<stream>#<resource>`, `level:<stream>`, `game`):
    `nodes`, `wires`, `messages` (by hash) and `overview`. The changes are those of
    `workspace`, or of the game's own one on the disk. See docs/logic-graph.md."""

def logic_messages(
    game: "Game",
    name: str,
    search: bool = False,
    original: bool = False,
    workspace: Optional["Workspace"] = None,
) -> Any:
    """Who sends and who hears message `name` across the game (`None` when
    nobody does); with `search`, every message whose name contains `name`."""

def logic_missions(game: "Game") -> list[dict[str, Any]]:
    """The missions: `name` and `streams`."""

def logic_schema() -> dict[str, Any]:
    """What the schema of SimGroup pins covers."""

def message_info(name: str) -> dict[str, Any]:
    """What is known about a message (a name, or a hash as `0x` and eight
    hexadecimal digits): `kind` (`engine`, `game`, `custom`, `unknown`),
    `name`, `hash`, `usage`, `senders` and `listeners` (class, attribute
    index, objects over the whole game), `scope`, `streams`, `mentions`,
    `data` (`"unknown"` so far), `summary`, `sent_by`, `conf`, `source` and
    `collides_with` (the game message a new name shares its hash with).
    Needs no game. See docs/logic-graph.md §2.1."""

def message_search(text: str, limit: int = 40) -> list[dict[str, Any]]:
    """Messages of the game files whose name contains `text`, as
    `message_info` gives them."""

def enum_values(key: Optional[str] = None) -> Any:
    """A value list of the game (`family`, `city`, `venue`, `building_type`,
    `weapon`, `crew_specialty`, `sound_category`, `emotion`): `title`,
    `kind`, `source`, `conf`, `values` (`name`, `value`, `hash`, `note`).
    Without a key, the list of every list. The same values with `Literal`
    types are in `doctor_toolkit.gf2_types`."""

def attr_types(class_name: str) -> list[dict[str, Any]]:
    """What the attributes of the packet of a SimGroup class mean: `index`,
    `name`, `type` (`MsgIn`, `MsgOut`, `Ref<Class>`, `Res<type>`,
    `Enum<list>`, `Seconds`, `Money`, `Bool`), `conf`, `seen`."""

def logic_check(game: "Game", workspace: Optional["Workspace"] = None) -> dict[str, Any]:
    """Checks the messages of the SimGroups the workspace changes: `custom`
    (new names), `problems` (`error` — a new name with the hash of a game
    message; `warning` — heard but never sent, sent but never heard), `ok`."""

def logic_run(
    game: "Game",
    scope: str,
    events: list[str] | None = None,
    until: float | None = None,
    steps: int = 20000,
    seed: int = 1,
    lua: bool = True,
    reactions: list[dict[str, Any]] | None = None,
    breaks: list[str] | None = None,
    compare: str | None = None,
    original: bool = False,
    workspace: Optional["Workspace"] = None,
) -> dict[str, Any]:
    """Runs the logic of a scope without the game: `journal` (who sent what
    to whom and when), `stop`, `time`, `steps`, `actors`, `variables` and
    `comparison` with a journal of the game (`compare`: its JSON text).
    `events` as in `logic-run --events` (default `["load"]`). See
    docs/logic-graph.md §9."""

def script_trial(
    source: Union[StrPath, Mapping[str, Any]],
    steps: Sequence[str] = ...,
    digits: Optional[int] = None,
) -> dict[str, Any]:
    """Runs a script without the game: a graph (a dict) or a file (`.lua`, `.luac`, a graph
    as JSON). `steps`: `send:MESSAGE`, `wait:SECONDS`, `var:NAME=NUMBER`, `player:X,Y,Z`,
    `relay:FROM=TO`, `stop`."""

def script_nodes() -> list[dict[str, Any]]:
    """The kinds of nodes a visual script is made of, with their pins."""

def save_bone_map(rig: Mapping[str, Any], path: StrPath) -> None:
    """Writes the bone map an import used (`rig` of its summary) to a file, to change it and give it back as `skeleton={"map": path}`."""

def mission_example(full: bool = False) -> MissionSpec:
    """An example of the description `Workspace.create_mission` takes."""

def find_games() -> list[dict[str, Any]]:
    """Installed copies of the game: `path`, `profile`, `found_by`, `launch`."""

def release_check(
    game: "Game", path: StrPath, trial: bool = True, dir: Optional[StrPath] = None
) -> dict[str, Any]:
    """Checks a finished mod file before a release: `ok`, `issues`, `trial`, …"""

def read_save(path: StrPath, chunks: Sequence[str] = ...) -> Any:
    """A save of the game as a dict (read only); a folder gives a list of its saves."""

def param_schemas() -> dict[str, Any]:
    """The JSON Schemas of the dicts methods take, by their name in
    `doctor_toolkit.params`."""

def script_compile(graph_json: Union[str, Mapping[str, Any]]) -> dict[str, Any]:
    """Compiles a visual script graph (JSON text or a dict): `source` (Lua), `chunk`
    (bytes, or `None` with errors) and `diagnostics` (dicts with `severity`,
    `node`, `pin`, `message`)."""

def character_glb(
    game: "Game",
    stream: str,
    database: str,
    set: str,
    choices: Optional[list[str]] = None,
    lod: int = 0,
    format: str = "glb",
) -> bytes:
    """A character of a parts database (`partsdb`) as binary glTF, or as
    `format`: `fbx`, `usdz`, `usd`/`usda`/`usdc` (without textures).

    `choices`: `"slot=variant"`, `"preset=item"` or `"tag=name"`; unset slots
    take the first variant of the set. Material swaps and morphs are applied.
    """

def animation_glb(
    game: "Game",
    stream: str,
    bank: int,
    clips: Optional[list[str]] = None,
    database: Optional[str] = None,
    set: Optional[str] = None,
    database_stream: str = "gf2/globalfolder/characters/allcharacters",
    format: str = "glb",
    data: Optional[bytes] = None,
) -> bytes:
    """Clips of the animation bank (`bnk` resource index) as glTF animations
    (or `format` as for `character_glb`), on the rig skeleton or on the
    character `database`/`set`. `data`: the bank to read instead of the game's,
    the workspace version (`Workspace.data(key)`)."""

def read_model(path: Union[str, os.PathLike[str]]) -> dict[str, Any]:
    """What a model file (glTF, FBX, OBJ, USD) holds as the importer reads it:
    `parts`, `materials`, `joints`, `clips`, `warnings` (Y up, metres)."""

def animation_bank(data: bytes) -> dict[str, Any]:
    """Clips of an animation bank (`bnk` data): names, frames, bone sets."""

def animation_graph(data: bytes) -> dict[str, Any]:
    """Node graph of an animation bank: `entries` (node trees), `issues`, `slots`."""

def mod_info(path: StrPath) -> dict[str, Any]:
    """Contents of a mod package (verified) or an old toolkit patch (`.vpat`)."""

def build_level_game(root: StrPath, content: str = "town") -> dict[str, Any]:
    """Writes a miniature game with a level; see `doctor_toolkit.testing`."""

def build_sample_game(root: StrPath) -> dict[str, Any]:
    """Writes a miniature synthetic game; see `doctor_toolkit.testing`."""

# -------------------------------------------------------------------- game

class Game:
    """An installed game: streams (`.str`) and tables of contents (`.toc`)."""

    def __init__(self, root: StrPath) -> None: ...
    @property
    def root(self) -> Path: ...
    @property
    def profile(self) -> str: ...
    @property
    def streams(self) -> list[str]:
        """Names of all streams, e.g. `gf2/frontend`."""
    @property
    def tocs(self) -> list[str]:
        """Paths of the tables of contents relative to the game directory."""
    def stream_files(self) -> list[dict[str, Any]]:
        """`name`, `path`, `size` of every stream."""
    def has_stream(self, name: str) -> bool: ...
    def stream(self, name: str) -> "Stream":
        """Opens a stream; `KeyError` when there is none."""
    def resources(
        self, type: Optional[TypeSpec] = None, streams: Optional[Sequence[str]] = None
    ) -> "ResourceIter":
        """Iterates over resources of the game or of some streams."""
    def resource(self, key: Key) -> "Resource":
        """The resource with this key; `KeyError` when there is none."""
    def read(self, key: Key) -> bytes:
        """Decompressed data of a resource."""
    def toc(self, path: str) -> dict[str, Any]:
        """A table of contents: `version`, `files` (`name`, `hash`, `data_size`, `deps`)."""
    def index(self, cache: Union[None, bool, StrPath] = None) -> "Index":
        """The game index; cached in the user cache directory by default."""
    def workspace(self, dir: Optional[StrPath] = None, create: bool = True) -> "Workspace":
        """Opens (or creates) the workspace, by default `<game>/_doctor_toolkit/workspace`."""
    def init_workspace(self, dir: Optional[StrPath] = None) -> "Workspace":
        """Creates an empty workspace; refused when one exists."""
    def mods(self) -> "ModManager":
        """The mod manager of the game."""
    def unpack(
        self,
        out: StrPath,
        streams: Optional[Sequence[str]] = None,
        types: Optional[Sequence[TypeSpec]] = None,
        *,
        keys: Optional[Sequence[Key]] = None,
        index: Optional["Index"] = None,
        dds: bool = False,
        wav: bool = False,
        raw: bool = True,
        views: bool = True,
        model_assets: bool = True,
        model_format: str = "glb",
        overwrite: bool = False,
    ) -> dict[str, Any]:
        """Writes resources in common formats with a manifest (`doctor-toolkit unpack`);
        models as `model_format` (glb, fbx, obj, usd, usda, usdc, usdz), which `pack`
        imports back when edited. Files changed since an earlier `unpack` are kept and
        listed in `kept`, unless `overwrite`."""
    def pack(
        self,
        dir: StrPath,
        workspace_dir: Optional[StrPath] = None,
        dry_run: bool = False,
        take_files: bool = False,
    ) -> dict[str, Any]:
        """Records the changed files of an unpacked directory in the workspace. A file
        whose resource was edited in the workspace too is an error (nothing is recorded),
        unless `take_files`."""
    def integrity(self, full: bool = False) -> list[dict[str, Any]]:
        """`path`, `condition`, `changed` of every stream and table of contents."""
    def archive_entries(self) -> list[dict[str, Any]]:
        """`archive`, `name`, `size` of every entry of the `.viv` sound archives."""
    def archive_sound(self, name: str) -> "Sound":
        """A streamed sound of the `.viv` archives by entry name."""

class Stream:
    """A memory-mapped stream file; iterating yields its resources."""

    @property
    def name(self) -> str: ...
    @property
    def rel_path(self) -> str: ...
    @property
    def path(self) -> Path: ...
    @property
    def size(self) -> int:
        """File size in bytes."""
    @property
    def data_size(self) -> int:
        """Sum of the decompressed resource sizes."""
    def __len__(self) -> int: ...
    def __getitem__(self, index: int) -> "Resource": ...
    def __iter__(self) -> "ResourceIter": ...
    def resources(self, type: Optional[TypeSpec] = None) -> list["Resource"]: ...
    def find(self, type: Optional[TypeSpec] = None, id: Optional[int] = None) -> Optional["Resource"]:
        """The first resource of a type whose last id is `id`."""
    def get(self, key: Key) -> Optional["Resource"]: ...
    def read(self, index: int) -> bytes: ...
    def textures(self) -> list["Texture"]: ...

class Resource:
    """One resource of a stream."""

    @property
    def stream(self) -> str: ...
    @property
    def index(self) -> int: ...
    @property
    def key(self) -> str: ...
    @property
    def type(self) -> str: ...
    @property
    def type_id(self) -> int: ...
    @property
    def ids(self) -> list[int]: ...
    @property
    def id(self) -> int:
        """The last id, the name hash for most types."""
    @property
    def data_size(self) -> int: ...
    @property
    def stored_size(self) -> int: ...
    @property
    def compressed(self) -> bool: ...
    @property
    def mem_policy(self) -> str: ...
    @property
    def alignment(self) -> int: ...
    def read(self) -> bytes:
        """The decompressed data."""
    def parse(self) -> Any:
        """`Texture`, `StringTable`, `Model`, `Font`, `list[Sound]` or a dict, by type."""
    def texture(self) -> "Texture": ...
    def string_table(self) -> "StringTable": ...
    def model(self) -> "Model": ...
    def to_dict(self) -> dict[str, Any]: ...

class ResourceIter(Iterator[Resource]):
    def __iter__(self) -> "ResourceIter": ...
    def __next__(self) -> Resource: ...

# ----------------------------------------------------------------- formats

class Texture:
    """A texture (`tg4h` + `tg4d`)."""

    @property
    def name(self) -> str: ...
    @property
    def package(self) -> str: ...
    @property
    def name_hash(self) -> int: ...
    @property
    def width(self) -> int: ...
    @property
    def height(self) -> int: ...
    @property
    def format(self) -> str: ...
    @property
    def kind(self) -> str:
        """`flat`, `cube` or `volume`."""
    @property
    def mip_count(self) -> int: ...
    @property
    def layer_count(self) -> int: ...
    @property
    def srgb(self) -> bool: ...
    @property
    def data_size(self) -> int: ...
    @property
    def params(self) -> dict[int, Union[str, int]]: ...
    @property
    def keys(self) -> Optional[Tuple[str, str]]:
        """Keys of the `tg4h` and `tg4d`, or `None`."""
    @property
    def data(self) -> bytes:
        """Pixel data as stored."""
    def header_bytes(self) -> bytes: ...
    def to_dds(self) -> bytes: ...
    def to_png(self, layer: int = 0) -> bytes: ...
    def rgba(self, layer: int = 0) -> Tuple[int, int, bytes]:
        """`(width, height, rgba)` of the largest mip level."""
    def replaced_by(self, image: bytes) -> "Texture":
        """A replacement made from a picture: PNG, DDS, TGA, WebP, BMP or JPEG (nothing is recorded)."""
    def to_dict(self) -> dict[str, Any]: ...

class StringTable:
    """A string table (`lh2`); changes stay in the object until recorded."""

    @classmethod
    def parse(cls, data: bytes) -> "StringTable": ...
    @property
    def key(self) -> Optional[str]: ...
    @property
    def version(self) -> int: ...
    @property
    def flags(self) -> int: ...
    @property
    def languages(self) -> list[str]: ...
    @property
    def language_count(self) -> int: ...
    @property
    def hashes(self) -> list[int]: ...
    def __len__(self) -> int: ...
    def __contains__(self, hash: int) -> bool: ...
    def __getitem__(self, hash: int) -> str: ...
    def __setitem__(self, hash: int, text: str) -> None:
        """Sets the string in every language column."""
    def get(self, hash: int, language: int = 0) -> Optional[str]: ...
    def set(self, hash: int, text: str, language: int = 0) -> None: ...
    def items(self, language: int = 0) -> list[Tuple[int, str]]: ...
    def to_dict(self) -> dict[str, Any]: ...
    def to_bytes(self) -> bytes: ...
    def copy(self) -> "StringTable": ...

class Model:
    """A model (`mesh` + `meshvolatile`)."""

    @property
    def name(self) -> str: ...
    @property
    def key(self) -> str: ...
    @property
    def bounding_sphere(self) -> list[float]: ...
    @property
    def aabb_min(self) -> list[float]: ...
    @property
    def aabb_max(self) -> list[float]: ...
    @property
    def bones(self) -> list[Tuple[int, int]]: ...
    @property
    def records(self) -> list[dict[str, Any]]: ...
    def vertices(self, record: int) -> dict[str, Any]:
        """Packed little-endian buffers: `positions` (float32x3), `normals`, ..."""
    def triangles(self, record: int) -> bytes:
        """Packed little-endian uint32x3."""
    def to_glb(self, index: Optional["Index"] = None) -> bytes:
        """Binary glTF; with the index, materials, textures and skeleton are embedded."""
    def export(
        self,
        path: Union[str, os.PathLike[str]],
        index: Optional["Index"] = None,
        format: Optional[str] = None,
    ) -> list[str]:
        """Writes the model as glb, fbx, obj, usd, usda, usdc or usdz (default
        from the extension); returns the paths written."""

class Font:
    """A font (`ffn`) with its atlas texture."""

    @property
    def name(self) -> str: ...
    @property
    def version(self) -> int: ...
    @property
    def metrics(self) -> list[int]: ...
    @property
    def pages(self) -> list[int]: ...
    @property
    def glyphs(self) -> list[dict[str, Any]]: ...
    @property
    def atlas(self) -> Optional[Texture]: ...
    def covers(self, char: str) -> bool: ...
    def to_dict(self) -> dict[str, Any]: ...

class Sound:
    """A sound of an `sbk` bank or of the `.viv` archives (EA-XAS)."""

    @property
    def index(self) -> Optional[int]: ...
    @property
    def name(self) -> Optional[str]: ...
    @property
    def codec(self) -> int: ...
    @property
    def channels(self) -> int: ...
    @property
    def sample_rate(self) -> int: ...
    @property
    def sample_count(self) -> int: ...
    @property
    def loop_start(self) -> Optional[int]: ...
    @property
    def duration(self) -> float: ...
    def pcm(self) -> bytes:
        """Interleaved int16 little-endian samples."""
    def to_wav(self) -> bytes: ...
    def to_snu(self) -> bytes: ...

# -------------------------------------------------------------- navigation

class Index:
    """Every resource of a game with its names and references."""

    def __len__(self) -> int: ...
    @property
    def stream_count(self) -> int: ...
    @property
    def cache_file(self) -> Optional[Path]: ...
    @property
    def report(self) -> dict[str, Any]: ...
    @property
    def record_errors(self) -> int: ...
    def refresh(self) -> None:
        """Re-reads the streams changed since the index was built."""
    def search(self, query: str, limit: int = 1000) -> list[dict[str, Any]]:
        """Search results: `key`, `label`, `type`, `stream`, `index`, `hits`; limit 0 = all."""
    def count(self, query: str) -> int: ...
    def record(self, key: Key) -> dict[str, Any]: ...
    def refs(self, key: Key) -> dict[str, Any]:
        """`uses`, `used_by` and `copies` of a resource."""
    def users(self, keys: Sequence[str]) -> list[dict[str, Any]]:
        """What names the resources: ask before `Workspace.remove_resources`."""
    def keys(self, type: Optional[TypeSpec] = None, stream: Optional[str] = None) -> list[str]: ...
    def lookup(self, hash: int) -> list[Tuple[str, str]]:
        """Names of a hash known from the builtin lists and the game."""

# --------------------------------------------------------------- workspace

class Workspace:
    """Edits kept on disk with undo/redo, written into the game by `apply`."""

    @property
    def dir(self) -> Path: ...
    def __len__(self) -> int: ...
    def __contains__(self, key: Key) -> bool: ...
    @property
    def changes(self) -> list[dict[str, Any]]: ...
    @property
    def keys(self) -> list[str]: ...
    @property
    def history(self) -> list[dict[str, Any]]: ...
    @property
    def undo_label(self) -> Optional[str]: ...
    @property
    def redo_label(self) -> Optional[str]: ...
    def data(self, key: Key) -> Optional[bytes]: ...
    def original_data(self, key: Key) -> Optional[bytes]: ...
    def read(self, key: Key) -> bytes:
        """Edited data, or the game's when the resource is not changed."""
    def set_data(
        self, key: Key, data: bytes, label: Optional[str] = None, storage: str = "keep"
    ) -> bool: ...
    def set_many(
        self, edits: Mapping[str, bytes], label: Optional[str] = None, storage: str = "keep"
    ) -> int:
        """One operation per stream; returns the number of operations recorded."""
    def import_texture(self, key: Key, image: bytes, purpose: Optional[str] = None) -> Texture:
        """Records a texture from a picture: PNG, DDS, TGA, WebP, BMP or JPEG. `purpose`:
        `color`, `cutout`, `alpha`, `normal`, `mask` (that of the original by default)."""
    def import_model(
        self,
        key: Key,
        path: Union[str, os.PathLike[str]],
        new_name: Optional[str] = None,
        retarget: Sequence[Union[int, str]] = ...,
        dry_run: bool = False,
        states: Optional[str] = None,
        objects: Sequence[str] = ...,
        materials: Sequence[str] = ...,
        collision: Optional[str] = None,
        scale: Optional[float] = None,
        *,
        stream: Optional[str] = None,
        placement: Optional[Placement] = None,
        skeleton: Optional[BoneChoice] = None,
        new_states: bool = False,
        state_when: Sequence[str] = ...,
        make_lods: Sequence[str] = ...,
    ) -> dict[str, Any]:
        """Imports a model file (glTF, FBX, OBJ, USD) over a mesh or metamodel, or as a new model set (in `stream`); returns the summary. `states`: the states of a metamodel that get the model, `intact` (usual), `all` or names. `objects`: what objects of the file are for (`wreck=destroyed`). `materials`: materials made from scratch (`Wood=gf_basic:cutout`). `collision`: `mesh`, `simple`, `parts`, `hull` or `box`. `skeleton`: the bone map of a skeleton that is neither the game's nor Mixamo's nor Unreal Engine's; the summary says which joint is which bone (`rig`). `new_states`: add the states and levels of detail the file has objects for (`pump@damaged`, `pump@lod2`) and the model lacks; `state_when`: when they are shown (`damaged: health=1-50`); `make_lods`: far models made of the near one (`lod1=25`, percent of triangles)."""
    def edit_states(
        self,
        key: Key,
        edits: Optional[Sequence[StateEdit]] = None,
        dry_run: bool = False,
    ) -> dict[str, Any]:
        """The states of a metamodel and changes of them: `{"add": {"name", "like", "when"}}`, `remove`, `rename`, `when`, `transition`. Without `edits` lists them."""
    def export_model(self, key: Key, index: Optional[Index] = None) -> bytes:
        """The workspace version of a mesh or metamodel as GLB, the file `import_model` takes back."""
    def import_animation(
        self,
        key: Key,
        path: Union[str, os.PathLike[str]],
        clip: str,
        add: bool = False,
        animation: Optional[str] = None,
        looping: Optional[bool] = None,
        scheme: int = 4,
        max_angle: float = 0.002,
        max_shift: float = 0.0005,
        dry_run: bool = False,
        *,
        skeleton: Optional[BoneChoice] = None,
    ) -> dict[str, Any]:
        """Imports an animation (glTF, FBX, USD) over a clip of a `bnk` bank, or as a new clip with a named entry; returns the summary. `skeleton`: the bone map of a skeleton that is neither the game's nor Mixamo's nor Unreal Engine's, the same as for `import_model`."""
    def set_clip_events(self, key: Key, clip: str, events: Sequence[Mapping[str, Any]]) -> bool:
        """Replaces the events of a clip (time in ticks, 2 per frame); one operation."""
    def set_animation_graph(self, key: Key, graph: Mapping[str, Any]) -> bool:
        """Replaces the node graph of a bank (`entries` as `animation_graph` gives); one operation."""
    def string_table(self, key: Key) -> StringTable: ...
    def set_string_table(self, table: StringTable, key: Optional[Key] = None) -> bool: ...
    def edit_strings(
        self, key: Key, strings: Mapping[int, str], language: Optional[int] = None
    ) -> bool: ...
    def file_keys(self) -> list[str]:
        """Changed files outside the streams: `viv:<archive entry>`, `file:<path>`."""
    def file_data(self, key: str) -> bytes:
        """Current contents of a file outside the streams (change or original)."""
    def set_file(self, key: str, data: bytes, label: Optional[str] = None) -> None:
        """Records new contents of a file outside the streams (one operation)."""
    def import_sound(self, target: str, path: str | os.PathLike[str], **options: Any) -> float:
        """Replaces `<sbk key>#<sound>` or a `.viv` entry with an audio file; returns seconds.

        Options: `start`, `end`, `trim_silence`, `gain`, `normalize`, `fade_in`, `fade_out`,
        `loop` (`**{"loop": "whole"}`), `loop_end`, `crossfade`, `pairs`, `pair_files`, `rate`,
        `channels`.
        """
    def revert_files(self, keys: Sequence[str]) -> bool: ...
    def revert(self, keys: Sequence[str]) -> bool: ...
    def revert_all(self) -> bool: ...
    def remove_resources(self, keys: list[str]) -> bool: ...
    def stale(self) -> list[dict[str, Any]]:
        """Changes made on other data than the game gives now (a mod under them was updated)."""
    def rebase(
        self,
        only: Optional[Sequence[str]] = None,
        keep: Optional[Sequence[str]] = None,
        take_base: Optional[Sequence[str]] = None,
    ) -> dict[str, Any]:
        """Moves the stale changes onto the game's data as one operation: merged, kept or given up."""
    def undo(self) -> Optional[str]: ...
    def redo(self) -> Optional[str]: ...
    def reload(self) -> None: ...
    def status(self) -> dict[str, Any]: ...
    def diff(self, filter: Optional[str] = None) -> list[dict[str, Any]]: ...
    def apply(self, streams: Optional[Sequence[str]] = None, force: bool = False) -> dict[str, Any]:
        """Writes the changes into the game (backups, atomic writes, TOC sizes)."""
    def unapply(self, force: bool = False) -> dict[str, Any]:
        """Puts the original files back; the changes stay pending."""
    # -- several actions as one

    def batch(self, label: str) -> "Batch":
        """`with workspace.batch("Label"):` — what the block records is one
        undoable operation; an exception takes all of it back."""

    # -- objects of a level: `<SimGroup key>:<number>` (or `:<GUID>`)

    def zones(self, prefix: str = "") -> list[dict[str, Any]]:
        """Streams with SimGroups: `name`, `level`, `simgroups`, `meshes`, `metamodels`, `bytes`."""
    def zone_presets(self) -> list[dict[str, Any]]:
        """Sets of zones from the world grids: `id`, `kind`, `level`, `title`, `streams`, …"""
    def objects(
        self,
        stream: str,
        filter: Optional[str] = None,
        near: Optional[Point] = None,
        radius: float = 30.0,
    ) -> list[dict[str, Any]]:
        """Objects of a stream or of the streams below a prefix: `object`, `class_name`,
        `name`, `guid`, `position`, `model`, `distance`."""
    def object(self, object: str) -> dict[str, Any]:
        """One object: place, `model`, `attributes` by `Class.attribute`, `links`."""
    def set_object(
        self,
        object: str,
        values: Optional[Mapping[str, Any]] = None,
        model: Optional[int] = None,
        force: bool = False,
    ) -> bool:
        """Sets attributes (`{"Class.attribute": value}`, `None` for the default) and the model."""
    def move_objects(
        self,
        objects: Names,
        *,
        position: Optional[Point] = None,
        offset: Optional[Point] = None,
        rotation: Optional[Point] = None,
        scale: Optional[Point] = None,
        on_ground: bool = False,
        zones: Sequence[str] = ...,
    ) -> list[dict[str, Any]]:
        """Moves, turns (degrees about X, Y, Z) and scales objects."""
    def duplicate_objects(self, objects: Names, offset: Point = ...) -> list[str]:
        """Copies objects in their SimGroups; returns the names of the copies."""
    def remove_objects(self, objects: Names) -> list[dict[str, Any]]:
        """Removes objects; returns what still names them (as `references`)."""
    def references(self, objects: Names) -> list[dict[str, Any]]:
        """What names the objects: `guid`, `key`, `object`, `class`, `attribute`."""
    def add_object(
        self,
        group: str,
        template: Optional[str] = None,
        *,
        class_name: Optional[str] = None,
        position: Optional[Point] = None,
        on_ground: bool = False,
        zones: Sequence[str] = ...,
        model: Optional[int] = None,
        clone_model: Optional[str] = None,
        collision: Optional[str] = None,
        force: bool = False,
    ) -> dict[str, Any]:
        """Adds a copy of `template`, or an empty object of `class_name`: `object`, `guid`,
        `model`, `cloned`."""
    def place_model(
        self,
        path: StrPath,
        sample: str,
        position: Point,
        *,
        name: Optional[str] = None,
        collision: Optional[str] = "mesh",
        on_ground: bool = False,
        zones: Sequence[str] = ...,
        max_texture: Optional[int] = None,
        placement: Optional[Placement] = None,
    ) -> dict[str, Any]:
        """Puts a model file into a level as a new object made after `sample` (an object, or
        a stream whose best object is taken)."""
    def ground(
        self, zones: Names, point: Point, direction: Optional[Point] = None
    ) -> Optional[dict[str, Any]]:
        """The collision below a point, or along a ray from it."""
    def walk_route(
        self,
        zones: Names,
        start: Point,
        end: Point,
        *,
        height: float = 1.8,
        radius: float = 0.35,
        step: float = 0.45,
    ) -> dict[str, Any]:
        """Walks a player from `start` to `end` without the game: `outcome`, `path`, `blocked_by`."""

    # -- new streams, SimGroups and resources

    def add_stream(
        self,
        name: str,
        parent: str,
        *,
        load: str = "on_demand",
        tocs: Sequence[str] = ...,
        guid: Optional[str] = None,
    ) -> dict[str, Any]:
        """Creates a stream; `load`: `on_demand`, `with_parent`, `auto_load`."""
    def remove_stream(self, name: str) -> int:
        """Removes a stream the workspace created with all in it."""
    @property
    def new_streams(self) -> list[dict[str, Any]]: ...
    def add_simgroup(
        self,
        stream: str,
        copy_of: Optional[str] = None,
        objects: Optional[Sequence[int]] = None,
    ) -> str:
        """Adds a SimGroup, empty or with copies of objects of another; returns its key."""
    def clone_resources(
        self,
        resources: Names,
        to: Optional[str] = None,
        *,
        retarget: Sequence[str] = ...,
        keep_references: bool = False,
        seed: Optional[str] = None,
    ) -> dict[str, Any]:
        """Clones resources of one stream under new ids: `clones` (new key by old), `added`,
        `retargeted`."""
    def add_resource(
        self,
        stream: str,
        type: str,
        file: StrPath,
        *,
        ids: Optional[str] = None,
        before: Optional[str] = None,
        policy: Optional[str] = None,
        alignment: Optional[int] = None,
        compress: bool = False,
    ) -> str:
        """Adds a resource with the raw data of a file; returns its key."""
    def grid_cells(self, level: str) -> list[dict[str, Any]]:
        """The cells of the world grids of a level."""
    def add_grid_cell(
        self,
        level: str,
        stream: str,
        min: Point,
        max: Point,
        *,
        lod: str = "high",
        name: Optional[str] = None,
        on_enable: bool = False,
        guid: Optional[str] = None,
    ) -> dict[str, Any]:
        """The game loads `stream` when the player is near the box."""
    def remove_grid_cell(self, level: str, stream: str) -> None: ...
    def copy_zone(
        self,
        streams: Names,
        to: str,
        parent: str,
        level: str,
        offset: Point,
        *,
        also: Sequence[str] = ...,
        venue: Optional[Tuple[int, int]] = None,
        owner: Optional[str] = None,
        prefix: Optional[str] = None,
    ) -> dict[str, Any]:
        """Copies a place of the game to another one, into a new stream."""
    def forget_history(self, keep: int = 0) -> dict[str, Any]:
        """Drops old operations and the data only they used; their changes stay."""

    # -- logic and scripts

    def logic_connect(self, sender: str, listener: str) -> list[dict[str, Any]]:
        """Connects two pins, `"<object>:<pin>"`; returns the attributes set."""
    def logic_disconnect(
        self, sender: str, listener: str, force: bool = False
    ) -> list[dict[str, Any]]: ...
    def scripts(self, stream: str) -> list[dict[str, Any]]:
        """Visual scripts of a level stream: `script`, `resource`, `objects`, `start`, `graph`."""
    def deploy_script(self, stream: str, graph: Union[str, Mapping[str, Any]]) -> dict[str, Any]:
        """Compiles a visual script and puts it into a level stream."""
    def remove_script(self, stream: str, name: str) -> None: ...

    # -- checks

    def validate(
        self, filter: Optional[str] = None, project: Optional[StrPath] = None
    ) -> dict[str, Any]:
        """Checks the edits: `ok`, `errors`, `warnings`, `new_messages`, …"""
    def release_check(
        self,
        name: str = "My mod",
        *,
        id: Optional[str] = None,
        version: str = "1.0",
        author: str = "",
        description: str = "",
        url: Optional[str] = None,
        keys: Optional[Sequence[str]] = None,
        preview: Optional[bytes] = None,
        deltas: bool = True,
        relations: Optional[ModRelations] = None,
        native: Optional[NativeModules] = None,
        trial: bool = True,
        dir: Optional[StrPath] = None,
    ) -> dict[str, Any]:
        """Whether the changes can be released as a mod: `ok`, `issues`, `trial`, …"""
    def check_refs(self, streams: Optional[Names] = None) -> list[dict[str, Any]]:
        """What the resources of streams refer to and the game would not find."""

    # -- game parameters and venues

    def game_params(self, filter: Optional[str] = None) -> list[dict[str, Any]]:
        """Parameters of the curated list with their values."""
    def set_game_params(
        self, params: Mapping[str, float], multiply: bool = False
    ) -> list[dict[str, Any]]:
        """Sets parameters (or multiplies their values); returns what changed."""
    def balance(self, table: Optional[str] = None, *, lang: str = "en") -> list[dict[str, Any]]:
        """A table of the balance by rows; without `table`, the tables."""
    def set_balance(
        self,
        table: str,
        columns: Sequence[str],
        rows: Sequence[str] = ...,
        *,
        group: Optional[str] = None,
        value: Optional[float] = None,
        multiply: Optional[float] = None,
        add: Optional[float] = None,
        revert: bool = False,
    ) -> list[dict[str, Any]]:
        """Changes the chosen cells of a table of the balance."""
    def balance_csv(self, table: str, *, lang: str = "en", originals: bool = False) -> bytes:
        """A table of the balance as a CSV file."""
    def import_balance(self, data: bytes) -> list[dict[str, Any]]:
        """Records what a table edited as CSV changes."""
    def venues(self, level: str) -> list[dict[str, Any]]: ...
    def add_venue(
        self,
        level: str,
        id: int,
        like: int,
        *,
        owner: Optional[str] = None,
        position: Optional[Point] = None,
        guid: Optional[str] = None,
    ) -> dict[str, Any]: ...
    def set_venue(
        self,
        level: str,
        id: int,
        *,
        owner: Optional[str] = None,
        kind: Optional[int] = None,
        flags: Optional[int] = None,
        position: Optional[Point] = None,
    ) -> dict[str, Any]: ...
    def remove_venue(self, level: str, id: int) -> None: ...
    def venue_economy(self) -> list[dict[str, Any]]:
        """The venues of the strategy game: income, guards, crime ring."""
    def set_venue_economy(
        self, id: int, settings: Optional[VenueEconomy] = None, *, like: Optional[int] = None
    ) -> dict[str, Any]: ...
    def remove_venue_economy(self, id: int) -> None: ...

    # -- missions, characters, conversations

    @property
    def missions(self) -> list[str]:
        """Missions made from a description."""
    def create_mission(
        self, mission: MissionSpec, *, dry_run: bool = False, force: bool = False
    ) -> dict[str, Any]:
        """Makes a mission from its description (`mission_example`)."""
    def check_mission(self, id: str) -> dict[str, Any]:
        """Checks a mission and plays its logic without the game."""
    def characters(
        self, filter: Optional[str] = None, language: str = "en"
    ) -> list[dict[str, Any]]:
        """The characters a new one can be made after."""
    def appearance(self, character: str) -> dict[str, Any]:
        """What a character wears and can wear."""
    def create_character(self, character: CharacterSpec) -> dict[str, Any]: ...
    def check_character(self, character: str, streams: Sequence[str] = ...) -> dict[str, Any]: ...
    def cars(self, traffic: Optional[str] = None) -> list[dict[str, Any]]:
        """The cars a new one can be made after, or the lists of cars of the districts."""
    def create_car(
        self, path: StrPath, car: CarSpec, *, dry_run: bool = False
    ) -> dict[str, Any]:
        """Makes a car from a model file with an object for each part."""
    def check_car(self, car: str) -> dict[str, Any]: ...
    @property
    def dialogues(self) -> list[str]: ...
    def read_dialogue(self, dialogue: str, language: str = "en") -> dict[str, Any]:
        """A conversation: `conversation` (text), `nodes`, `tree`, `issues`, `started_by`,
        `voices` (who speaks), `unrecorded` (lines some voice has no recording of), …"""
    def play_dialogue(
        self,
        dialogue: str,
        answers: Sequence[str] = ...,
        variables: Mapping[str, int] = ...,
    ) -> dict[str, Any]:
        """Plays a conversation by its tree alone."""
    def create_dialogue(self, script: DialogueScript) -> dict[str, Any]: ...
    def edit_dialogue(
        self,
        dialogue: str,
        changes: Sequence[DialogueEdit],
        voices: Optional[Mapping[str, Union[str, Sequence[str]]]] = None,
    ) -> dict[str, Any]:
        """Changes the tree of a conversation; `voices` are the chatter sets that
        get new words of `player` and `npc` (all who start it by default)."""
    def start_dialogue(self, dialogue: str, start: Optional[DialogueStart] = None) -> str:
        """Gives a conversation to a character or an object; returns the object that starts it."""

    # -- models, textures, materials, clothes, texts, voices

    def build_collision(
        self, key: str, kind: str = "mesh", path: Optional[StrPath] = None, dry_run: bool = False
    ) -> dict[str, Any]:
        """Builds the collision of a metamodel; `kind`: `mesh`, `simple`, `parts`, `hull`, `box`."""
    def retexture(
        self, key: str, image: bytes, purpose: Optional[str] = None
    ) -> dict[str, Any]:
        """Replaces a texture in every stream that has a copy of it."""
    def set_material(
        self, key: str, params: Mapping[str, Sequence[float]], this_stream_only: bool = False
    ) -> dict[str, Any]:
        """Sets parameters of a material (`{"g_TintColor0": [1, 0, 0, 1]}`) in all its copies."""
    def document(self, key: str, text: bool = False) -> Any:
        """The document of a material, collision, effect or cover table (what a
        project keeps as `.json`), or its text."""
    def edit_document(
        self,
        key: str,
        edits: Sequence[tuple[str, Any] | str],
        this_stream_only: bool = False,
    ) -> dict[str, Any]:
        """Sets values of the document by their paths, `(path, value)`; a path
        alone is taken out. Changes every copy unless `this_stream_only`:
        `changed`, `label`, `copies`, `changed_copies`, `skipped`."""
    def parts_database(self, key: str) -> dict[str, Any]: ...
    def add_outfit_part(self, key: str, part: NewPart) -> dict[str, Any]: ...
    def allow_outfit(self, key: str, allow: AllowVariant) -> dict[str, Any]: ...
    def add_string(
        self,
        name: str,
        text: str,
        translations: Mapping[str, str] = ...,
        tables: Sequence[str] = ...,
    ) -> dict[str, Any]:
        """Adds a string to the language tables: `name`, `hash`, `tables`, `warning`."""
    def add_voice_line(
        self,
        path: StrPath,
        speaker: str,
        event: str,
        name: str,
        *,
        subtitles: Mapping[str, str] = ...,
        weight: float = 1.0,
        only: bool = False,
        category: Optional[str] = None,
        all_copies: bool = False,
    ) -> dict[str, Any]: ...
    def set_subtitles(self, entry: str, texts: Mapping[str, str]) -> None: ...
    def retime_subtitle(
        self,
        entry: str,
        line: int,
        start_ms: Optional[int] = None,
        duration_ms: Optional[int] = None,
    ) -> dict[str, Any]: ...

    # -- mods

    def build_mod(
        self,
        out: StrPath,
        name: str,
        *,
        id: Optional[str] = None,
        version: str = "1.0",
        author: str = "",
        description: str = "",
        url: Optional[str] = None,
        keys: Optional[Sequence[str]] = None,
        preview: Optional[bytes] = None,
        deltas: bool = True,
        relations: Optional[ModRelations] = None,
        native: Optional[NativeModules] = None,
    ) -> dict[str, Any]:
        """Builds a mod file. With `deltas` a changed SimGroup, string table,
        parts database or world grid is stored as operations that the mod
        manager merges with other mods (format version 6). `relations`: what the
        mod needs and does not work with; `native`: executable code it brings."""

class Batch:
    """A context manager of `Workspace.batch`."""

    def __enter__(self) -> Workspace: ...
    def __exit__(self, exc_type: Any, _exc_value: Any, _traceback: Any) -> bool: ...

# ----------------------------------------------------------------- project

class Project:
    """A mod as a folder of source files (`docs/project.md`), built into the
    workspace when they change."""

    def __init__(
        self, path: StrPath, game: Game | None = None, workspace_dir: StrPath | None = None
    ) -> None: ...
    @staticmethod
    def create(
        game: Game,
        path: StrPath,
        *,
        name: str | None = None,
        id: str | None = None,
        author: str = "",
        streams: list[str] | None = None,
        types: list[TypeSpec] | None = None,
        from_workspace: bool = False,
        workspace_dir: StrPath | None = None,
        index: Index | None = None,
        dds: bool = False,
        model_format: str = "glb",
        shared: bool = True,
        empty: bool = False,
    ) -> Project:
        """Makes a project in a new or empty folder from streams of the game
        (with what the workspace adds to them) or from what the workspace
        changes (the resources it replaces and adds, the streams it creates).
        With `empty`: a project with its own workspace and no sources."""
    @property
    def root(self) -> Path: ...
    @property
    def name(self) -> str: ...
    @property
    def id(self) -> str: ...
    def entries(self) -> list[dict[str, Any]]:
        """`id`, `kind`, `type`, `name`, `ids`, `files`, `keys` of every entry."""
    def status(self) -> dict[str, Any]:
        """`entries` (`id`, `state`, `kind`, `type`, `name`, `patch`),
        `unknown_files`, `new_streams` (name, built), `removed_streams`,
        `warnings`, `to_build`. The state `conflict`: the file and the
        workspace both changed since the last build."""
    def build(
        self,
        *,
        only: list[str] | None = None,
        force: bool = False,
        dry_run: bool = False,
        take_files: bool = False,
    ) -> dict[str, Any]:
        """Builds changed entries into the workspace as one operation:
        `built`, `up_to_date`, `errors`, `conflicts`, `warnings`, `seq`. An
        entry in conflict is not built, unless `take_files`: then its files
        replace the edits of the workspace."""
    def pull(self, only: list[str] | None = None, take_workspace: bool = False) -> list[str]:
        """Writes the workspace's version of out-of-sync entries into their
        files: all of them, or an error and none. An entry in conflict is an
        error, unless `take_workspace`: then its files are replaced."""
    def convert(self, only: list[str] | None = None, to: str = "document") -> dict[str, Any]:
        """Writes entries as documents (`to="raw"`: as raw data): `converted`
        (pairs of ids: before, now), `kept`. What they build does not change."""
    def sources(self, index: Index | None = None) -> dict[str, Any]:
        """Writes sources for everything the project's own workspace holds
        (added resources and new streams too): `added`, `pulled`, `removed`,
        `streams`, `files`, `bytes`, `notes`."""
    def build_mod(
        self, out: StrPath, preview: StrPath | None = None, stale_ok: bool = False
    ) -> dict[str, Any]:
        """A mod of the project's changes in the workspace: `resources`,
        `added`, `file_size`. Sources that are not built are an error, unless
        `stale_ok`."""
    def release_check(
        self,
        preview: Optional[bytes] = None,
        trial: bool = True,
        dir: Optional[StrPath] = None,
    ) -> dict[str, Any]:
        """Whether the project can be released (as `Workspace.release_check`)."""
    def variants(self) -> list[dict[str, Any]]:
        """The groups of variants of the mod and what each variant changes."""
    @property
    def base(self) -> Optional[dict[str, Any]]:
        """The mods the project is made on: `exclusive`, `mod`."""
    def record_base(self) -> list[str]:
        """Takes the base from the mods of the game; returns the mods left out."""
    def check_base(self) -> list[str]:
        """How the mods of the game differ from the base, in words."""
    def bring_base(
        self, force: bool = False, ignore_compatibility: bool = False
    ) -> dict[str, Any]:
        """Brings the mods of the game to the base and writes them."""

def project_object_guid(scope: str, name: str) -> str:
    """GUID (32 hexadecimal digits) a project gives the new object `name`."""

# -------------------------------------------------------------------- mods

class ModManager:
    """The installed mods of a game, in load order."""

    @property
    def dir(self) -> Path: ...
    @property
    def mods(self) -> list[dict[str, Any]]: ...
    def manifest(self, id: str) -> dict[str, Any]: ...
    def install(
        self,
        path: StrPath,
        enable: bool = True,
        variants: Optional[Mapping[str, Sequence[str]]] = None,
    ) -> dict[str, Any]: ...
    def variants(self, id: str) -> list[dict[str, Any]]:
        """What the player chooses in an installed mod: groups with their variants."""
    def choose(self, id: str, variants: Mapping[str, Sequence[str]]) -> bool:
        """Chooses variants (group → ids); whether the choice is another one now."""
    def review(self, path: StrPath) -> Optional[dict[str, Any]]:
        """What installing the mod file would change of the installed version."""
    def places(self, enabled_only: bool = True) -> list[dict[str, Any]]:
        """Pairs of mods that put their own things into one place of the world."""
    def export_set(
        self,
        out: StrPath,
        name: str = "Mods",
        description: str = "",
        with_mods: bool = False,
        all: bool = False,
    ) -> int:
        """Writes the mods as they are arranged as one file; returns its size."""
    def import_set(
        self,
        path: StrPath,
        folders: Sequence[StrPath] = (),
        without_missing: bool = False,
    ) -> dict[str, Any]:
        """Sets up the file of a set: `installed`, `missing`."""
    def install_workspace(
        self,
        workspace: Workspace,
        name: str,
        *,
        id: Optional[str] = None,
        version: str = "1.0",
        author: str = "",
        description: str = "",
        url: Optional[str] = None,
        keys: Optional[Sequence[str]] = None,
        deltas: bool = True,
        relations: Optional[ModRelations] = None,
        native: Optional[NativeModules] = None,
    ) -> dict[str, Any]: ...
    def uninstall(self, id: str) -> None: ...
    def enable(self, id: str, enabled: bool = True) -> None: ...
    def move(self, id: str, position: int) -> None: ...
    def sort(self, dry_run: bool = False) -> list[str]: ...
    def dependents(self, id: str) -> list[str]: ...
    def conflicts(self, enabled_only: bool = True) -> list[dict[str, Any]]: ...
    def compare(self, first: str, second: str) -> list[dict[str, Any]]: ...
    def disputes(self, first: str, second: str) -> list[dict[str, Any]]: ...
    def reconcile(
        self,
        first: str,
        second: str,
        prefer: str | None = None,
        take: dict[str, str] | None = None,
    ) -> tuple[str, list[str]]: ...
    def clashes(self, enabled_only: bool = True) -> list[dict[str, Any]]: ...
    def check(self) -> list[str]: ...
    def status(self) -> dict[str, Any]: ...
    def apply(self, force: bool = False, ignore_compatibility: bool = False) -> dict[str, Any]: ...
    def unapply(self, force: bool = False) -> dict[str, Any]: ...
    def export(self, id: str, out: StrPath) -> int: ...
