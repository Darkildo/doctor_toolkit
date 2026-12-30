---
type: question
status: known
confidence: bench
editions: ["1.0.789.0"]
stages: [72, 96]
sources: ["docs/analysis/game-bench.md §146.3", "docs/analysis/game-bench.md §125.1", "docs/formats/treemodel.md §3, §6", "research/treemodel_build.py", "godfather2.exe 0x009D28D0"]
tags: [question, treemodel, tooling]
updated: 2026-12-30
---
# `treemodel`: последнее поле вершин листьев и сборка новых деревьев

**Ответ: поле на картинку не влияет, своё дерево собрать можно.**

- **Последнее поле вершин листьев вида 1** хранит k/255: у углов 0 и 3
  k = 216–255, у углов 1 и 2 k = 1–40 (18 620 карточек). Загрузчик
  `0x009D28D0` и четыре вершинных шейдера листьев его не используют,
  замена 1 на 0 на стенде ничего не изменила.
- **Новое дерево.** `research/treemodel_build.py` собирает ресурс из OBJ:
  ствол, карточки к камере и неподвижные листы. Дерево с новым id,
  добавленное в поток вместе со своей метамоделью, игра показала целиком.

## Осталось неизвестным

Что записывал в поле исходный экспортёр. Импорта дерева в редакторе нет,
это задача тулкита.

## Связанное

- [Тип ресурса `treemodel`](../resources/treemodel.md)
- [docs/formats/treemodel.md](../../formats/treemodel.md) §6
