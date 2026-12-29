---
type: question
status: known
confidence: bench
editions: ["1.0.789.0"]
stages: [72, 96]
sources: ["docs/formats/havok.md §1.3", "docs/analysis/game-bench.md §105", "godfather2.exe 0x004B6330"]
tags: [question, physics, havok]
updated: 2026-12-29
---
# Смещённые коллизии реквизита заведений и террейна

Сдвига в игре нет. Свойство `CollisionHavok4Part.ClientSpace` говорит, чьей матрицей ставить тело: `false` — экземпляра metamodel (со всеми вложенными размещениями), `true` — объекта-хозяина. Коллизия вложенной модели с `true` уже хранится на месте части, поэтому и кажется сдвинутой.

На стенде 14 коллизий вложенных частей с `true` стоят от объекта, три с `false` — от части; исключений нет.

Тулкит исправлен: уровень ставит такие коллизии как игра, а импорт сбрасывает `ClientSpace` у части, чью коллизию заменил, — новая строится в пространстве модели.

## Связанное

- [Опыт на стенде](../experiments/characters-and-collision-on-bench.md)
- [Физика: Havok и коллизии](../engine/physics.md)
- [Тип ресурса `hkx`](../resources/hkx.md)
- [docs/formats/havok.md](../../formats/havok.md) §1.3, §5
