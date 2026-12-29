---
type: research
status: known
confidence: bench
editions: ["1.0.789.0"]
stages: [90]
sources: ["docs/analysis/money-and-skills.md", "docs/analysis/game-bench.md §106"]
tags: [research, upgrades, economy]
updated: 2026-12-29
---
# Этап 90: Деньги, навыки и улучшения

- Состояние: сделано 2026-12-29.
- Целевое издание: только PC 1.0.789.0.

## Что выяснено

- Кто и когда меняет деньги игрока, как логика проверяет и списывает их — [money-and-skills.md](../../analysis/money-and-skills.md).
- Все атрибуты [UpgradeData](../classes/UpgradeData.md): поле, читатель, смысл.
- Навык в одиночной игре выдают кольцо и бесплатная цена.
- Девять классов названы по коду: `UpgradeData`, `TestScore`, `ExecuteScoreEvent`, `EntityDamageDealer`, `TestUpgrade`, `RewardDestructible`, `Bank`, `JobReward`, `DonControlGadget`.

## Вопросы этапа

- [Хватает ли денег](../questions/money-check-in-logic.md) — решён
- [Навык в одиночной игре](../questions/upgrade-grant-single-player.md) — решён
- [Деньги и аптечка](../questions/item-cash-and-health-pack.md) — решён
- [Остальные атрибуты `UpgradeData`](../questions/upgrade-remaining-skills.md) — частично
- [`Family` 8 — урон пуль](../questions/family-strength.md), [`Reduced Law Costs`](../questions/reduced-law-costs.md) — решены раньше

## Не сделано

- Смысл чисел `Vice Grip`, `Dangerous Appearance` и множителей точного прицела 45, 52, 59.
- Где добыча из банка становится деньгами семьи.

Проверки в игре — [опыт](../experiments/money-and-skills-on-bench.md).
