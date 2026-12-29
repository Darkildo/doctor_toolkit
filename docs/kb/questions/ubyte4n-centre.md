---
type: question
status: known
confidence: exe
editions: ["1.0.789.0"]
stages: [72, 96]
sources: ["docs/formats/geometry.md §5", "godfather2.exe 0x004CC4E0, шейдеры exe"]
tags: [question, geometry]
updated: 2026-12-29
---
# Точный центр UBYTE4N у нормалей и касательных

127,5. Вершинные шейдеры мешей распаковывают нормаль как `байт / 255 · 2 − 1`; скиннинг на процессоре пишет `n · 127,5 + 127,5` с отбрасыванием дробной части. Точного нуля нет: 127 и 128 дают −1/255 и +1/255. DEC3N делится на 511. Тулкит кодирует так же.

## Связанное

- [Тип ресурса `mesh`](../resources/mesh.md)
- [docs/formats/geometry.md](../../formats/geometry.md) §5, §8
