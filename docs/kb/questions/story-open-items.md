---
type: question
status: partial
confidence: exe
editions: ["1.0.789.0"]
stages: [77]
sources: ["docs/analysis/story.md §3, §6, §7, §10", "docs/analysis/game-bench.md §75", "docs/analysis/game-bench.md §40", "docs/analysis/game-bench.md §73"]
tags: [question, story, missions, interface]
updated: 2026-12-29
---
# Что осталось открытым в сюжете и заданиях

## Что выяснено

- Смерть в своём задании проверена на стенде в [§75](../../analysis/game-bench.md). После «Continue» возвращается первая цель.
- [Разбор сюжета](../../analysis/story.md) описывает реле перехода (11), перезапуска (12) и режима 2 (13) в §3.1, выходы 1 и 2 `EnterExitTrigger` в §3.6, запись в историю в §6.2 и этапы услуг в §6.4. Первое появление подсказки добавляет текст в историю. Для цели и фанфары такой записи не найдено.
- Проверка величины описана в [TestScore](../classes/TestScore.md), суммы наград в [документе счёта](../../formats/score.md) §3. См. также [HitMission](../../analysis/families.md) §7 и [UnlockCheck](../../analysis/crew.md) §10.

## Следующий шаг

1. Сравнить «History Log» после показа цели и после первого показа подсказки. Проверить блок истории в сохранении.
2. Найти вызывающего `0x008FD380` с режимом 2. Установить все правила подбора участников и замены наград `DynamicJob`.
3. Проверить появление `UIJobInfo` видов 0 и 1 в списке «Взгляда дона» по сообщению показа. В данных игры этих видов нет.

## Связанное

- [Сюжет и миссии](../systems/story.md), [классы сюжета: адреса](../exe/story-classes.md)
- [Опыт этапа 77](../experiments/story-bench.md)
- [docs/analysis/story.md](../../analysis/story.md) §10
