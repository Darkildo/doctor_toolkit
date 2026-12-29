---
type: question
status: partial
confidence: bench
editions: ["1.0.789.0"]
stages: [89]
sources: ["data/gf2/class_behavior.toml", "docs/analysis/new-resources.md §3", "docs/analysis/game-bench.md §72", "docs/analysis/game-bench.md §84", "docs/analysis/game-bench.md §104"]
tags: [question, vehicles, modding]
updated: 2026-12-29
---
# Что нужно для полностью новой машины

Машина со своей моделью [работает в игре](../experiments/new-car-own-model.md): стоит на колёсах, возит игрока, мнётся и ездит в трафике. Делает её `car create` (мастер «New car»), состав разобран на странице [«Из чего собрана машина»](../exe/vehicle-model.md).

## Чего не знаем

- Звук новой машины не слушали: пакеты `SimpleCarAudio` и `CarAudio` остаются от образца.
- Пробитые стёкла и колёса, пассажиры сзади, погоня, гараж и сохранение в игре не проверены. Сгоревший вид работает: машина горит, взрывается и остаётся кузовом `body_dead` из файла (этап 89).
- Зачем нужны восемь мест у машины (`WhiteboxCar` 15–30): похоже на укрытия, это предположение. `car create` растягивает их вместе с кузовом.
- Машина с другим числом колёс или дверей, чем у образца: подвеска в `7f1d424f` описывает четыре колеса, больше не пробовали.

## Следующий шаг

На стенде сесть в машину с напарником и проехать у полиции. Для звука нужен запуск, который кто-то слышит.

## Связанное

- [Транспорт и трафик](../systems/vehicles.md)
- [Физика машин: пакеты](vehicle-physics-packets.md)
- [Опыт: взрыв новой машины](../experiments/world-zones-water-traffic.md)
- [Опыт: трафик на новой суше](../experiments/new-land-traffic.md)
