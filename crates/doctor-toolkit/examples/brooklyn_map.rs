//! Render the player map without a game installation.
//! cargo run --locked -p doctor-toolkit --example brooklyn_map
use doctor_toolkit::{
    level::{
        city::{
            Project,
            campaign::{Campaign, Pin},
        },
        new_district::Street,
    },
    mission::{GoalKind, Start},
};
use std::fmt::Write;
use std::path::Path;

const DEST: &str = "../../docs/images/brooklyn-map.svg";
const SCALE: f32 = 1.37;
const INK: &str = "#112c38";
const PAPER: &str = "#f7f1df";
const GOLD: &str = "#ffd176";
const COLOURS: [&str; 6] = [GOLD, "#ffa086", "#82dbc4", "#9acdf8", "#c2b9ff", "#e8aace"];

fn position([x, z]: [f32; 2]) -> (f32, f32) {
    (
        (53. + (-145. - x) * SCALE).round(),
        (140. + (576. - z) * SCALE).round(),
    )
}
fn flat([x, _, z]: [f32; 3]) -> [f32; 2] {
    [x, z]
}

fn label(id: &str) -> (&str, i32, i32) {
    match id {
        "bk_market" => ("Рынок", 12, -8),
        "bk_yard" => ("Склады", 12, 16),
        "bk_square" => ("Площадь", 18, 2),
        "bk_park" => ("Парк", -6, 8),
        "bk_port" => ("Порт", -10, -4),
        "bk_foundry" => ("Литейная", 9, 29),
        "bk_garage" => ("Мастерская", 0, 0),
        "bk_heights" => ("Жилые дома", 0, 0),
        "bk_courthouse" => ("Площадь у суда", 0, 0),
        "bk_mill" => ("Мельница", 0, 0),
        "bk_canal" => ("Канал", 0, 0),
        "bk_printing" => ("Типография", 0, 0),
        "bk_garden" => ("Сквер", 0, 0),
        "bk_theatre" => ("Театр", 0, 0),
        "bk_college" => ("Колледж", 0, 0),
        "bk_quay" => ("Набережная", 0, 0),
        "bk_point" => ("Северный\nмыс", 0, 0),
        "bk_brewery" => ("Пивоварня", 0, 0),
        "bk_terrace" => ("Террасы", 0, 0),
        "bk_plaza" => ("Северная\nплощадь", 0, 0),
        "bk_green" => ("Зелёный\nквартал", 0, 0),
        _ => panic!("Missing player-facing label for {id}"),
    }
}

#[derive(Default)]
struct Map(String);

impl Map {
    fn text(&mut self, at: (f32, f32), class: &str, tint: &str, text: &str) {
        let (x, y) = at;
        let s = text
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        writeln!(
            self.0,
            r#"<text x="{x}" y="{y}" class="{class}" fill="{tint}">{s}</text>"#
        )
        .unwrap();
    }
    fn rect(&mut self, lo: [f32; 2], hi: [f32; 2], fill: &str) {
        let (x, y) = position(hi);
        let (x1, y1) = position(lo);
        let (w, h) = (x1 - x, y1 - y);
        writeln!(
            self.0,
            r#"<rect x="{x}" y="{y}" width="{w}" height="{h}" fill="{fill}"/>"#
        )
        .unwrap();
    }
    fn road(&mut self, road: &Street, bridge: bool) {
        let mut d = String::from("M");
        for &p in &road.points {
            let (x, y) = position(p);
            write!(d, "{x} {y} ").unwrap();
        }
        if road.closed {
            d.push('Z');
        }
        let width = (SCALE * road.width()).round();
        let stroke = if bridge { GOLD } else { "#79959a" };
        let weight = if bridge { 4 } else { 1 };
        writeln!(self.0,r#"<path d="{d}" stroke="{INK}" stroke-width="{width}"/><path d="{d}" stroke="{stroke}" stroke-width="{weight}"/>"#).unwrap();
    }
    fn token(&mut self, (x, y): (f32, f32), code: &str, colour: &str) {
        let shape = if code.starts_with('У') {
            "M-21 14V-5L0-18 21-5V14Z"
        } else if code.len() == 3 && code.is_ascii() {
            "M-22-14H22V14H-22Z"
        } else {
            "M0-18 17 0 0 18-17 0Z"
        };
        writeln!(self.0,r#"<path transform="translate({x} {y})" d="{shape}" fill="{colour}" stroke="{INK}" stroke-width="3"/>"#).unwrap();
        self.text((x, y + 6.), "token", INK, code);
    }
}

fn render() -> Result<String, Box<dyn std::error::Error>> {
    let city = Project::brooklyn()?;
    let plan = city.preview()?;
    let campaign = Campaign::brooklyn()?;
    let run = campaign.preview(&city)?;
    let story = campaign.story.as_ref().unwrap();
    assert_eq!(
        (city.blocks.len(), city.approaches.len(), run.missions.len()),
        (21, 2, 6),
        "Review captions and marker spacing for the new district layout"
    );
    let active = |id: &str| {
        campaign.businesses.iter().any(|b| b.at.block == id)
            || campaign.shelters.iter().any(|p| p.block == id)
            || story.bank.block == id
            || story.residence.block == id
    };

    let ru: toml::Value = toml::from_str(include_str!("../../doctor-toolkit-mods/i18n/ru.toml"))?;
    let entrance = |pin: &Pin| {
        let b = city.blocks.iter().find(|b| b.id == pin.block).unwrap();
        let lot = b.pins.iter().find(|l| l.id == pin.lot).unwrap();
        position(flat(lot.entrance()))
    };
    let mut m = Map::default();
    m.0.push_str(r##"<svg xmlns="http://www.w3.org/2000/svg" width="1700" height="1100" viewBox="0 0 1700 1100" role="img" aria-labelledby="title description" stroke-linejoin="round" stroke-linecap="round">
<title id="title">Бруклин · Война за набережную</title>
<desc id="description">Карта 21 квартала. Север сверху. Въезд Brooklyn ведёт к рынку и банку, Red Hook к порту. Список заданий справа.</desc>
<style>
text { font-family: 'DejaVu Sans',sans-serif; font-size: 19px }
.title { font-family: 'DejaVu Serif',serif; font-weight: bold; font-size: 55px }
.cap { font-weight: bold; letter-spacing: 3px; font-size: 17px }
.mid,.token,.place,.place2 { text-anchor: middle }
.token { font-size: 18px; font-weight: bold }
.place { font-size: 17px; font-weight: bold }
.place2 { font-size: 22px; font-weight: bold }
.job { font-size: 24px; font-weight: bold }
.name { font-size: 20px }
.note { font-size: 18px }
.code { text-anchor: end; font-size: 17px }
</style>
<defs><pattern id="grid" width="137" height="137" patternUnits="userSpaceOnUse"><path d="M137 0H0V137" stroke="#264651" stroke-width="1" fill="none"/></pattern></defs>
<rect width="1700" height="1100" fill="#112c38"/>
<rect x="28" y="115" width="1090" height="846" fill="url(#grid)" stroke="#40606b"/>
<rect x="1140" width="560" height="1100" fill="#f7f1df"/>
<text x="48" y="79" class="title" fill="#f7f1df">Бруклин</text>
<text x="392" y="58" class="cap" fill="#ffd176">ВОЙНА ЗА НАБЕРЕЖНУЮ</text>
<text x="392" y="85" fill="#abc2c4">Нью-Йорк · Куинс</text>
<text x="1088" y="76" class="code" fill="#abc2c4">21 квартал  /  2 въезда от доков</text>
<text x="1175" y="62" class="cap" fill="#112c38">ПОРУЧЕНИЯ ПО ПОРЯДКУ</text>
<text x="1175" y="96" fill="#43626b">Справа от названия — координаты старта.</text>
"##);
    for a in &city.approaches {
        for p in &a.district.land {
            m.rect(p.min, p.max, "#4f7478");
        }
    }
    for (i, b) in plan.blocks.iter().enumerate() {
        let active = active(&city.blocks[i].id);
        m.rect(
            b.min_xz,
            b.max_xz,
            if active { "#d8cba9" } else { "#456a70" },
        );
        for lot in &b.footprints {
            m.rect(
                lot.bounds[0],
                lot.bounds[1],
                if active { "#b4a789" } else { "#3b5d65" },
            );
        }
    }
    m.0.push_str("<g fill=\"none\">\n");
    for road in plan.blocks.iter().flat_map(|b| &b.roads) {
        m.road(road, false);
    }
    for a in &city.approaches {
        for road in &a.district.roads {
            m.road(road, true);
        }
    }
    m.0.push_str("</g>\n");
    for b in &city.blocks {
        let middle = [0, 1].map(|i| b.min[i] + b.size[i] * 0.5);
        let (x, y) = position(middle);
        let (name, dx, dy) = label(&b.id);
        let active = active(&b.id);
        let (style, col) = if active {
            ("place2", INK)
        } else {
            ("place", PAPER)
        };
        let lines = name.lines().count() as f32;
        for (i, line) in name.lines().enumerate() {
            let at = (
                x + dx as f32,
                y + dy as f32 + 6. + (2. * i as f32 - lines + 1.) * 10.,
            );
            m.text(at, style, col, line);
        }
    }
    for a in &city.approaches {
        let (x, y) = position(a.point);
        let [gx, _, gz] = a.district.connect[0].point;
        let (gx, gz) = position([gx, gz]);
        let (tx, ty, caption) = match a.block.as_str() {
            "bk_market" => (gx + 30., gz - 5., "К рынку и банку"),
            "bk_port" => (gx - 65., gz + 55., "К порту"),
            _ => panic!("Label the new approach"),
        };
        writeln!(m.0,r#"<path d="M{} {}l-10 15h20Z" fill="{GOLD}" stroke="{INK}" stroke-width="2"/><circle cx="{gx}" cy="{gz}" r="6" fill="{GOLD}"/>"#,x,y+6.).unwrap();
        m.text((tx, ty), "cap", GOLD, &a.gateway);
        m.text((tx, ty + 28.), "note", PAPER, caption);
    }

    m.0.push_str(
        r##"<g transform="translate(152 693)">
<circle r="51" fill="none" stroke="#65828a"/><circle r="43" fill="none" stroke="#65828a"/>
<path d="M0-58 11-11 60 0 11 11 0 58-11 11-60 0-11-11Z" fill="#87a6aa"/>
<path d="M0-58 11-11 0 0-11-11Z" fill="#ffd176"/>
<path d="M0-58V58M-60 0H60" stroke="#112c38"/>
<text x="0" y="-69" class="token" fill="#ffd176">С</text>
<text x="0" y="86" class="token" fill="#abc2c4">Ю</text>
<text x="-76" y="6" class="token" fill="#abc2c4">З</text>
<text x="76" y="6" class="token" fill="#abc2c4">В</text>
</g>
<path d="M84 841v12h137v-12M152.5 845v8" stroke="#f7f1df" stroke-width="3" fill="none"/>
<text x="152" y="883" class="mid" fill="#f7f1df">100 м</text>
<path d="M1175 119h492" stroke="#c3bba4"/>
"##,
    );
    let places = [
        ("Б", &story.bank, "Банк", COLOURS[1], 70.),
        ("Р", &story.residence, "Резиденция", COLOURS[5], 220.),
        (
            "У1",
            &campaign.shelters[0],
            "Дом профсоюза",
            "#9de1de",
            438.,
        ),
        (
            "У2",
            &campaign.shelters[1],
            "Квартира у парка",
            "#9de1de",
            762.,
        ),
    ];
    for (code, pin, name, c, x) in places {
        m.token(entrance(pin), code, c);
        m.token((x, 1012.), code, c);
        m.text((x + 34., 1019.), "name", PAPER, name);
    }
    m.text((48.,1069.),"note","#abc2c4","У1 и У2 — убежища с аптечками. Метки указывают на входы. Числа 710–719 — номера заведений.");
    let mut total = 0;
    for (i, job) in run.missions.iter().enumerate() {
        let Start::Place(place) = &job.start else {
            panic!("Unexpected start")
        };
        let [x, z] = flat(place.position);
        let y = 164. + i as f32 * 155.;
        let col = COLOURS[i];
        let (key, note) = match job.id.as_str() {
            "bkmarket" => ("market", "Захватите оба заведения."),
            "bkvault" => ("bank", "Дождитесь бойца. На спасение 180 секунд."),
            "bkyard" => ("yard", "Сдайте накладные в Доме профсоюза."),
            "bksquare" => ("square", "Удерживайте бильярдную 45 секунд."),
            "bkport" => ("port", "300 с на оба захвата и доставку в квартиру."),
            "bkestate" => ("estate", "Войдите в резиденцию у парка."),
            other => panic!("Unexpected mission {other}"),
        };
        let name = ru["wizard"]["campaign"][key].as_str().unwrap();
        writeln!(
            m.0,
            r#"<circle cx="1199" cy="{}" r="18" fill="{col}"/>"#,
            y - 8.
        )
        .unwrap();
        m.text((1199., y - 2.), "token", INK, &format!("{:02}", i + 1));
        m.text((1234., y), "job", INK, name);
        m.text(
            (1662., y - 1.),
            "code",
            "#43626b",
            &format!("X {x:.0}  Z {z:.0}").replace('-', "−"),
        );
        let mut row = y + 38.;
        for goal in &job.goals {
            if let GoalKind::Own {
                venue,
                marker: Some(at),
                ..
            } = goal.kind
            {
                let b = campaign.businesses.iter().find(|b| b.id == venue).unwrap();
                let text = b.name.translations.get("ru").unwrap();
                let code = venue.to_string();
                let point = position(flat(at));
                if total == 0 {
                    let (u, v) = point;
                    writeln!(
                        m.0,
                        r#"<path d="M{u} {v}v64h29" fill="none" stroke="{GOLD}" stroke-width="3"/>"#
                    )
                    .unwrap();
                    m.text((u + 40., v + 70.), "cap", GOLD, "СТАРТ 01");
                }
                m.token(point, &code, col);
                m.token((1199., row - 6.), &code, col);
                m.text((1234., row), "name", INK, text);
                row += 35.;
                total += 1;
            }
        }
        if key == "bank" {
            m.token((1199., row - 6.), "Б", col);
            m.text((1234., row), "name", INK, "Найдите заложника в хранилище.");
            row += 35.;
            m.text(
                (1234., row),
                "name",
                INK,
                "Выведите его через боковой выход.",
            );
            row += 35.;
        }
        match key {
            "yard" => m.token((1199., row - 5.), "У1", "#9de1de"),
            "port" => m.token((1199., row - 5.), "У2", "#9de1de"),
            "estate" => m.token((1199., row - 5.), "Р", col),
            _ => {}
        }
        m.text((1234., row), "note", "#43626b", note);
        writeln!(
            m.0,
            r##"<path d="M1175 {}h492" stroke="#c3bba4"/>"##,
            y + 124.
        )
        .unwrap();
    }
    assert_eq!(total, 10);
    m.0.push_str("</svg>\n");
    Ok(m.0)
}

fn check(out: &Path, data: &str) -> std::io::Result<()> {
    assert!(
        std::fs::read_to_string(out)?.replace("\r\n", "\n") == data,
        "Regenerate brooklyn-map.svg with cargo run --locked -p doctor-toolkit --example brooklyn_map"
    );
    Ok(())
}

#[test]
fn player_map_matches_city_and_campaign() -> Result<(), Box<dyn std::error::Error>> {
    let out = Path::new(env!("CARGO_MANIFEST_DIR")).join(DEST);
    check(&out, &render()?)?;
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = Path::new(env!("CARGO_MANIFEST_DIR")).join(DEST);
    let data = render()?;
    if std::env::args().nth(1).as_deref() == Some("--check") {
        check(&out, &data)?;
    } else {
        std::fs::write(out, data)?;
    }
    Ok(())
}
