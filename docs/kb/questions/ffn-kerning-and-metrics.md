---
type: question
status: partial
confidence: exe
editions: ["1.0.789.0"]
stages: [72, 94]
sources: ["docs/formats/resource-types.md §11", "crates/doctor-toolkit/src/resource/ffn.rs", "research/ui_effects.py"]
tags: [question, ui, fonts]
updated: 2026-12-29
---
# Шрифты `ffn`: раскладка кернинга и метрики

`0x004CFEC0` берёт из текущего глифа два u16 в +0x14 и +0x16 (число пар, индекс начала). Запись — u16 предыдущего кода и поправка i8. Ненулевых пар между глифами шрифта — 28 у `impact_lt_std`, 20 у `aachen_std_bold`.

`+0x18` заголовка задаёт высоту строки, `+0x1C` — базовую линию. Из трёх метрик не установлено назначение `+0x14` (43 у `impact_lt_std`).

## Следующий шаг

Проверить изменение только `+0x14` в копии `frontend` на многострочном тексте и проследить, читает ли его код раскладки Apt.

## Связанное

- [Тип ресурса `ffn`](../resources/ffn.md)
- [Интерфейс: APX (Apt), шрифты, строки](../engine/ui-apt.md)
- [docs/formats/resource-types.md](../../formats/resource-types.md) §11
