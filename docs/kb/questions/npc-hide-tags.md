---
type: question
status: known
confidence: exe
editions: ["1.0.789.0"]
stages: [72, 96]
sources: ["docs/formats/characters.md §1.3", "godfather2.exe 0x009C2860, 0x009C2E60, 0x0099C060, 0x0099B320"]
tags: [question, characters]
updated: 2026-12-29
---
# Кто ставит теги скрытия частей у NPC

Никто: у NPC теги скрытия не работают. Тег части читает одно место, `0x009C2860`, и зовёт его только сборка редактора внешности (`0x009C2E60`) — игрок и его команда. Остальных людей собирают `0x0099C060` и `0x0099B320`: случайный вариант каждого слота и все его части. Теги в базах NPC есть, но на вид не влияют.

Тулкит раньше прятал такие части у 69 из 1 251 набора в просмотре и экспорте; теперь теги ставятся только у базы `player`.

## Связанное

- [Персонажи](../systems/characters.md)
- [Тип ресурса `partsdb`](../resources/partsdb.md)
- [docs/formats/characters.md](../../formats/characters.md) §8
