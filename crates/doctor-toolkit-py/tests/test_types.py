"""The type stubs say what the module has, and `params.py` is up to date."""

import ast
import inspect
import json
import runpy
import shutil
import subprocess
import sys
from pathlib import Path

import pytest

import doctor_toolkit as dt
from doctor_toolkit import _native

ROOT = Path(__file__).resolve().parents[1]
STUBS = Path(_native.__file__).parent / "_native.pyi"
KINDS = {
    "posonlyargs": inspect.Parameter.POSITIONAL_ONLY,
    "args": inspect.Parameter.POSITIONAL_OR_KEYWORD,
    "kwonlyargs": inspect.Parameter.KEYWORD_ONLY,
}


def stub_parameters(function):
    """`(name, kind, default)` of a function of the stubs; `None` has no default."""
    a = function.args
    plain = a.posonlyargs + a.args
    defaults = [None] * (len(plain) - len(a.defaults)) + list(a.defaults)
    rows = [
        (arg.arg, KINDS["posonlyargs" if arg in a.posonlyargs else "args"], default)
        for arg, default in zip(plain, defaults)
    ]
    rows += [
        (arg.arg, KINDS["kwonlyargs"], default)
        for arg, default in zip(a.kwonlyargs, a.kw_defaults)
    ]
    if a.kwarg:
        rows.append((a.kwarg.arg, inspect.Parameter.VAR_KEYWORD, None))
    return rows


def differences(where, function, value):
    """What the stub of `value` gets wrong."""
    try:
        real = list(inspect.signature(value).parameters.values())
    except (TypeError, ValueError):
        return []
    said = [r for r in stub_parameters(function) if r[0] != "cls"]
    if [r[0] for r in said] != [p.name for p in real]:
        return [f"{where}: {[r[0] for r in said]} in the stubs, {[p.name for p in real]} in fact"]
    out = []
    for (name, kind, default), p in zip(said, real):
        if name != "self" and kind != p.kind and p.kind != inspect.Parameter.POSITIONAL_ONLY:
            out.append(f"{where}: `{name}` is {p.kind.description}")
        if (default is None) != (p.default is inspect.Parameter.empty):
            out.append(f"{where}: `{name}` has {'no ' if default is None else 'a '}default")
        elif default is not None and p.default is not Ellipsis:
            written = ast.literal_eval(default)
            if written is not Ellipsis and written != p.default:
                out.append(f"{where}: `{name}` is {p.default!r} by default, not {written!r}")
    return out


def members(value):
    return {
        name
        for name in vars(value)
        if not name.startswith("_") or name in ("__enter__", "__exit__")
    }


def test_stubs_match_the_module():
    tree = ast.parse(STUBS.read_text(encoding="utf-8"))
    functions = {n.name: n for n in tree.body if isinstance(n, ast.FunctionDef)}
    classes = {n.name: n for n in tree.body if isinstance(n, ast.ClassDef)}
    problems = []
    for name in dir(_native):
        value = getattr(_native, name)
        if name.startswith("_") or name in ("StrPath",):
            continue
        if inspect.isclass(value):
            if name not in classes:
                problems.append(f"no stub of the class {name}")
        elif callable(value) and name not in functions:
            problems.append(f"no stub of {name}")
    for name, function in functions.items():
        if not hasattr(_native, name):
            problems.append(f"{name} is not in the module")
        else:
            problems += differences(name, function, getattr(_native, name))
    for name, body in classes.items():
        value = getattr(_native, name, None)
        if value is None:
            problems.append(f"the class {name} is not in the module")
            continue
        said = {n.name: n for n in body.body if isinstance(n, ast.FunctionDef)}
        for missing in sorted(members(value) - set(said) - set(annotated(body))):
            problems.append(f"no stub of {name}.{missing}")
        for method, function in said.items():
            real = getattr(value, method, None)
            if real is None:
                problems.append(f"{name}.{method} is not in the module")
            elif method.startswith("__") and method != "__exit__":
                continue
            elif is_property(function) != inspect.isgetsetdescriptor(real):
                problems.append(f"{name}.{method}: a property in one place, a method in the other")
            elif not is_property(function):
                problems += differences(f"{name}.{method}", function, real)
    assert not problems, "\n".join(problems)


def annotated(body):
    return [n.target.id for n in body.body if isinstance(n, ast.AnnAssign)]


def is_property(function):
    return any(isinstance(d, ast.Name) and d.id == "property" for d in function.decorator_list)


def test_everything_is_exported():
    public = {n for n in dir(_native) if not n.startswith("_")}
    internal = {"build_sample_game", "build_level_game"}  # `doctor_toolkit.testing`
    assert public - internal - set(dir(dt)) == set()
    assert set(dt.__all__) <= set(dir(dt))
    assert len(dt.__all__) == len(set(dt.__all__))


def test_everything_is_documented():
    for cls in (dt.Workspace, dt.Project, dt.ModManager):
        bare = [n for n in members(cls) if not (getattr(cls, n).__doc__ or "").strip()]
        assert not bare, cls


def test_params_are_generated():
    script = ROOT / "tools" / "gen_params.py"
    if not script.exists():
        pytest.skip("not the source tree")
    done = subprocess.run([sys.executable, str(script), "--check"], capture_output=True, text=True)
    assert done.returncode == 0, done.stderr


def test_params_ignore_object_key_order():
    script = ROOT / "tools" / "gen_params.py"
    if not script.exists():
        pytest.skip("not the source tree")
    generate = runpy.run_path(str(script))["generate"]
    schemas = dt.param_schemas()
    reversed_keys = json.loads(
        json.dumps(schemas), object_pairs_hook=lambda pairs: dict(reversed(pairs))
    )
    assert generate(reversed_keys) == generate(schemas)


def test_params_are_types():
    schemas = dt.param_schemas()
    assert set(schemas) == set(dt.params.__all__)
    for name in schemas:
        assert getattr(dt.params, name) is not None
    assert "id" in dt.params.MissionSpec.__annotations__


@pytest.mark.skipif(shutil.which("mypy") is None, reason="needs mypy")
def test_mypy_accepts_the_package(tmp_path):
    package = Path(dt.__file__).parent
    use = tmp_path / "use.py"
    use.write_text(
        "import doctor_toolkit as dt\n"
        "from doctor_toolkit.params import VenueEconomy\n"
        "ws = dt.Game('x').workspace()\n"
        "with ws.batch('label') as same:\n"
        "    names: list[str] = same.duplicate_objects(['a:0'], offset=(1, 0, 0))\n"
        "economy: VenueEconomy = {'income': 5}\n"
        "ws.set_venue_economy(1, economy)\n"
        "ws.set_venue_economy(1, {'incom': 5})  # type: ignore[arg-type]\n"
    )
    done = subprocess.run(
        [
            shutil.which("mypy"), "--no-incremental", "--cache-dir", str(tmp_path / "cache"),
            "--warn-unused-ignores", "--python-version", "3.10",
            str(package / "_native.pyi"), str(package / "params.py"), str(use),
        ],
        capture_output=True, text=True, cwd=tmp_path,
        env={"PATH": "/usr/bin", "MYPYPATH": str(package.parent)},
    )
    assert done.returncode == 0, done.stdout + done.stderr
