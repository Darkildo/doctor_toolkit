---
type: research
status: known
confidence: bench
editions: ["1.0.789.0"]
stages: [91]
sources: ["docs/analysis/interactions.md", "docs/analysis/game-bench.md §108"]
tags: [research, grab, pressure, execution]
updated: 2026-12-29
---
# Этап 91: Взаимодействия

- Состояние: сделано 2026-12-29.
- Целевое издание: только PC 1.0.789.0.

## Что выяснено

- Кого можно схватить, сколько он держится и чем захват кончается; живой щит как отдельное состояние не найден: [interactions.md](../../analysis/interactions.md) §2.
- Как считается давление, точка слома, слабое место и выплата; как это менять данными и сообщением: §3.
- Какие казни есть, что их разрешает и как они связаны со способом убийства человека чести: §4.
- Как игра выбирает, о чём разговор, и откуда подсказка о способе: §5.
- Главное проверено в игре: [опыт](../experiments/interactions-on-bench.md); девять чисел вошли в параметры (`world.interact.*`).

## Вопросы этапа

- [Когда приём перестаёт давить](../questions/pressure-hold-limit.md) — открыт
- [Биты способа убийства без писателя](../questions/kill-method-bits.md) — отвечен частично
- [Непрочитанные атрибуты разговора и давления](../questions/interaction-attributes-unread.md) — открыт
