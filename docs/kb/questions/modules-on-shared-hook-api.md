---
type: question
status: partial
confidence: exe
editions: ["1.0.789.0"]
stages: [80]
sources: ["docs/analysis/asi-platform.md §5", "docs/analysis/asi-platform.md §9", "crates/doctor-toolkit-live/src/platform.rs", "crates/doctor-toolkit-platform-asi/src/hooks.rs", "docs/analysis/game-bench.md §115"]
tags: [question, hooks, modules]
updated: 2026-12-30
---
# Перевод модулей тулкита на общий API перехватов во время работы

В `platform::CLAIMS` сейчас 61 место. `doctor_live`, `doctor_render` и `doctor_crash` ставят перехваты сами в `DllMain`. Перед установкой они проверяют байты кода. Запроса на владение участком у платформы нет.

Для двух модов через ABI 1 учёт занятых мест уже работает. На [стенде](../../analysis/game-bench.md) §115 первый мод получил `hook_call`, второй получил −3 даже при прямом вызове `hook_call` после отказа `hook_check`. На 30-м такте оба получили по 30 сообщений. Проверено по одному месту каждого из четырёх модулей тулкита.

Слабые места: список мест модуля связи в реестре собран руками по его коду; перехват, поставленный чужим ASI-модом (не через платформу), реестру не виден.

## Следующий шаг

1. Экспорт платформы `doctor_platform_claim(адрес, длина, владелец)`; модули зовут его перед патчем, если платформа загружена, и не ставят перехват при отказе.
2. Одна таблица мест модуля связи в `doctor-toolkit-live`, из которой берут и `CLAIMS`, и его установка.
3. Повторить на стенде проверки модулей: журнал и все объекты, отладка, профиль, графический модуль, отчёт о падении.

## Связанное

- [ASI-платформа](../../analysis/asi-platform.md) §5
- [Модуль `doctor_live`](../engine/live-module.md)
- [Платформа нативных модов](../engine/native-mods.md)
