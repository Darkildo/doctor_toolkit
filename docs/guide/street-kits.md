# Оформление улиц / Street kits

[Карта Бруклина](../images/brooklyn-map.svg) · [English instructions](#english)

## Как собрать свой квартал

1. В **Мастера → Генератор кварталов** выберите режим **Остров с дорогой и домами**. Для начала возьмите ровную площадку 150 × 110 м и оставьте тротуар шириной 3 м.
2. На шаге **Застройка** выберите тип застройки, затем **Оформление улиц → Рынок**. Тип застройки определяет размеры и расстановку домов. Оформление добавляет детали зданий, обстановку, разметку и двор. Откройте **3D**, чтобы оценить проходы. Цвета условные. Прозрачная листва в предпросмотре выглядит как скрещённые плоскости.
3. Щёлкните дом на плане, задайте **Архитектура → Особняк** и введите в поле **Вывеска** текст `FULTON BANK`. Изменённый дом закрепится. Смена варианта или оформления сохранит этот дом вместе с его мебелью. При необходимости снимите закрепление, чтобы заменить дом при следующем расчёте.
4. В **Конструкторе зданий** расставьте предметы по этажам. В генераторе можно взять из этого шаблона весь дом, фасад с вывеской или только интерьер. Оставьте свободными путь от входа к лестнице и запасной выход. Проверьте двери и ступени в редакторе и самой игре.
5. Сохраните шаблон JSON и запишите квартал. Чтобы объединить несколько шаблонов, поместите их в массив `blocks` проекта города. Сверяйтесь с [примером Бруклина](../../examples/cities/brooklyn.json). Связи улиц, парковки и соседние участки влияют на ограждения, число машин и свободное место.

Вывеска сама по себе служит ориентиром. Хранилище, доход, охрану и захват настраивают отдельно. Режим **Только дома** оставляет прежний рельеф, дороги и двор игрового потока.

## Варианты

| Оформление | Street kit | JSON | Характерные детали |
|---|---|---|---|
| Базовое | Basic | поле отсутствует | Исходный вид квартала |
| Рынок | Market | `market` | Витрины, навесы, торговые ряды |
| Депо | Depot | `depot` | Двускатная крыша, складская площадка |
| Площадь | Town square | `square` | Ступенчатый фасад, брусчатка, башня с часами |
| Парк | Park | `park` | Газоны, деревья, скамьи |
| Порт | Docks | `port` | Контейнеры, портовый кран, водонапорная башня |
| Литейная | Foundry | `foundry` | Дымовые трубы и производственный двор |
| Жилые дома | Tenements | `residential` | Карнизы, озеленение |
| Мастерская | Workshop | `workshop` | Складские крыши, трубы и служебные проезды |
| Особняк | Mansion | `estate` | Колонны и фронтон над входом |

Значение `streetscape` относится ко всему кварталу, `architecture` и `sign` находятся в объекте `building` закреплённого дома. Отсутствие этих полей сохраняет прежний вид шаблона. Для надписей доступны до 24 латинских букв, цифры, пробелы, дефис, точка и апостроф. Буквы на модели прописные.

Во дворе генератор пропускает группы, для которых нет безопасной площадки. Для крана или башни может потребоваться увеличить участок или уменьшить плотность. Ограды у воды появляются при ширине тротуара от 2,8 м. Самостоятельно передвигать отдельные фонари и предметы двора в собранном потоке нельзя. Они объединены в модель участка. На один квартал отводится до десяти точечных источников наружного света. Лампы внутри зданий считаются отдельно.

Для въезда по мосту задайте в нужном элементе `approaches` поле `"gateway": "BROOKLYN"` рядом с `point` и `district`. Подходит прямая двухполосная дорога по центру полосы суши шириной 13,8–16 м, длиной от 10 м, с уклоном вдоль дороги или без него. Общая длина таких пролётов на одном подъезде ограничена 500 м. Оставьте обочины свободными. Мастер проверит, где можно поставить опоры, добавит ограждения и двойную осевую линию. Без `gateway` оформление моста отключено.

## Схема Бруклина

[Карта](../images/brooklyn-map.svg) строится из проектов города и кампании.
Из корня репозитория запустите `cargo run --locked -p doctor-toolkit --example brooklyn_map`.
Для проверки без перезаписи добавьте `-- --check`. После изменения названий или расположения кварталов проверьте подписи и метки.

## English

1. Open **Wizards → Block generator**, choose the island mode and start with a 150 × 110 m site and 3 m pavements.
2. Pick the building layout, then **Street kit → Market**. The layout controls lot sizes and placement. The kit adds facades, furnishings, road markings and a yard. Switch to **3D** to check clearances. Colours are approximate. Tree cutouts appear as crossed planes in this preview.
3. Select a house in plan view. Set **Architecture → Mansion** and enter `FULTON BANK` under **Sign**. The edit pins the building. A new seed or street kit keeps the pinned design and its contents. Unpin the lot to let the generator replace it. A sign is decorative. Configure the vault, guards, income and capture separately.
4. Add furniture in the building designer. Import the whole house, its facade and sign, or only its interior. Leave the entrance, stairs and emergency exit clear. Check access in the level editor and in game.
5. Save the JSON recipe before applying it. For several neighbourhoods, place the recipes in the city project's `blocks` array. Use the [Brooklyn project](../../examples/cities/brooklyn.json) as a reference. Parking spaces, crossings and neighbouring lots affect the available space. Buildings-only mode keeps the existing terrain, roads and yards.

The table above lists the JSON names for both the block's `streetscape` and an individual building's `architecture`. Store the optional `sign` alongside `architecture` inside `building`. Use up to 24 Latin letters, digits, spaces, periods, hyphens or apostrophes. Lettering appears in capitals. Omitting these fields preserves the basic design.

Yard groups are skipped if they would obstruct paths or entrances. A crane or clock tower may need more space. Waterfront railings require pavements at least 2.8 m wide. The yard and its fixtures form a single terrain model. Each block has up to ten exterior point lights, separate from interior lighting.

To dress a bridge, add `"gateway": "BROOKLYN"` next to `point` and `district` on an entry in `approaches`. Centre a straight two-lane road along a 13.8–16 m wide land strip at least 10 m long. The slope, if present, must run along the road. Leave both shoulders clear for the posts. The maximum combined length of these spans per approach is 500 m. Omit `gateway` to leave the approach undecorated.
