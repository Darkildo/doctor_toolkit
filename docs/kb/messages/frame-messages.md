---
type: message
status: partial
confidence: exe
editions: ["1.0.789.0"]
stages: [72, 58]
sources: ["docs/analysis/renderer.md §3", "docs/analysis/live-link.md §12.2", "docs/analysis/renderer.md §12", "research/render_commands.py"]
tags: [messages, engine, render]
updated: 2026-12-29
---
# Сообщения кадра: `iMsgBeforeRender` и другие

В `0x0040E1F0` главный поток рассылает `iMsgBeforeRender`, `iMsgPreRender`, `iMsgDoRender`, `iMsgDoRenderFullScreen`, `iMsgPreShowRaster`. Часть ветвей требует доступного вида. `iMsgDoRenderFullScreenDebug` зарегистрировано в `0x0040D640`, но не рассылается в этой функции кадра.

После `iMsgDoRender` и `iMsgDoRenderFullScreen` записывается одна команда `0x0110B068` с разными аргументами. При аргументе 0 исполняется дополнительный проход 26 перед общими проходами 0–25. После `iMsgPreShowRaster` в буфер попадает отложенный показ. Подробно — [рендер](../../analysis/renderer.md) §12.1.

Модуль связи использует `iMsgBeforeRender` (переменная с хэшем `0x01206960`) для свободной камеры.

## Связанное

- [Рендер](../engine/render.md)
- [Главный цикл](../engine/main-loop.md)
- [Поток рендера и буферы команд кадра](../exe/render-thread.md)
- [Шина сообщений: имена, подписка, отправка](../exe/message-bus.md)
- [Порядок команд внутри проходов кадра](../questions/render-pass-command-order.md)
- [Сообщения движка: полный список](engine-messages.md)
- [docs/analysis/renderer.md](../../analysis/renderer.md) §3
