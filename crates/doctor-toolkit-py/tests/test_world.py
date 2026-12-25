"""Parameters of the game, venues and their economy."""

import pytest

import doctor_toolkit as dt

from conftest import corpus_dir

DAMAGE = "weapons.pistol.damage"
RACKET = 115


def test_game_params(city):
    game, _, _ = city
    ws = game.workspace()
    (pistol,) = ws.game_params(DAMAGE)
    assert [v["value"] for v in pistol["values"]] == [25, 26, 27, 28]
    assert pistol["error"] is None and pistol["min"] is not None
    changed = ws.set_game_params({DAMAGE: 40})
    assert len(changed) == 4 and changed[0]["id"] == DAMAGE
    assert ws.set_game_params({DAMAGE: 40}) == []
    ws.set_game_params({DAMAGE: 0.5}, multiply=True)
    assert [v["value"] for v in ws.game_params(DAMAGE)[0]["values"]] == [20] * 4
    assert len(ws.history) == 2
    with pytest.raises(dt.InvalidArgumentError):
        ws.set_game_params({DAMAGE: -5})
    with pytest.raises(dt.InvalidArgumentError, match="weapons.none"):
        ws.set_game_params({"weapons.none": 1})
    assert len(ws.history) == 2


def test_balance(city):
    game, _, _ = city
    ws = game.workspace()
    assert {"weapons", "venues", "prices"} <= {t["id"] for t in ws.balance()}
    rows = {r["id"]: r for r in ws.balance("weapons")}
    assert rows["pistol_2"]["cells"]["damage"] == 26
    done = ws.set_balance("weapons", ["damage"], ["pistol_1", "pistol_2"], multiply=2)
    assert [(d["old"], d["new"]) for d in done] == [("25", "50"), ("26", "52")]
    assert len(ws.history) == 1
    data = ws.balance_csv("weapons", lang="ru")
    assert ws.import_balance(data) == []
    assert ws.import_balance(data.replace(b";52;", b";60,5;", 1))[0]["new"] == "60.5"
    with pytest.raises(dt.InvalidArgumentError):
        ws.set_balance("weapons", ["damage"], value=1, add=1)
    ws.set_balance("weapons", ["damage"], revert=True)
    assert not any(r["changed"] for r in ws.balance("weapons"))


def test_economy(city):
    game, _, _ = city
    ws = game.workspace()
    before = {v["id"]: v for v in ws.venue_economy()}
    assert before[RACKET]["income"] == 550
    now = ws.set_venue_economy(RACKET, {"income": 700, "guards": 3})
    assert now["income"] == 700 and now["guards"] == 3 and now["owner"] == before[RACKET]["owner"]
    assert len(ws.history) == 1
    with pytest.raises(dt.InvalidArgumentError, match="settings has no `incom`"):
        ws.set_venue_economy(RACKET, {"incom": 1})
    ws.remove_venue_economy(RACKET)
    assert RACKET not in {v["id"] for v in ws.venue_economy()}
    ws.undo()
    assert {v["id"]: v for v in ws.venue_economy()}[RACKET]["income"] == 700


@pytest.mark.skipif(corpus_dir() is None, reason="needs EARS_GF2_DIR")
def test_real_venues(corpus, tmp_path):
    ws = corpus.workspace(tmp_path / "ws")
    level = "gf2/queens"
    venues = {v["id"]: v for v in ws.venues(level)}
    assert len(venues) > 10
    like = next(iter(venues))
    new = max(v["id"] for v in ws.venues(level)) + 5000
    with ws.batch("A venue of my own"):
        made = ws.add_venue(level, new, like, owner="corleone", position=(1, 2, 3))
        assert made["position"] == [1, 2, 3] and made["id"] == new
        assert ws.set_venue(level, new, kind=0)["kind"] == 0
    assert len(ws.venues(level)) == len(venues) + 1
    ws.remove_venue(level, new)
    assert len(ws.venues(level)) == len(venues)
    with pytest.raises(dt.InvalidArgumentError, match="nothing to change"):
        ws.set_venue(level, like)
    with pytest.raises(dt.DoctorToolkitError):
        ws.set_venue(level, new, kind=1)
    readable = [p for p in ws.game_params() if p["error"] is None]
    assert len(readable) == len(ws.game_params()), [
        (p["id"], p["error"]) for p in ws.game_params() if p["error"]
    ]
