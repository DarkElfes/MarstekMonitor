# Marstek Monitor

Настільний застосунок (Windows, Electron) для моніторингу домашніх батарей **Marstek Venus C / D / E** у локальній мережі.
Він працює напряму через **Marstek Open API (Local API)**: JSON-RPC поверх UDP, порт 30000. Хмара не потрібна.
Це власна альтернатива [MarsTip](https://github.com/jsys/marstip).

*English summary below.*

![dashboard](docs/dashboard.png)

## Можливості

- **Пошук пристроїв** UDP-broadcast-ом (`Marstek.GetDevice`) по всіх мережевих інтерфейсах, а також **ручне введення IP**. Налаштування зберігаються.
- **Дашборд**: SOC %, залишок/номінальна ємність, потужність батареї (заряд/розряд), мережа з CT-лічильника (по фазах A/B/C), PV (Venus D), on-grid/off-grid (EPS), режим роботи, температура, лічильники енергії, Wi‑Fi, графік потужності за 10 хв.
- **Зрозумілий стан «немає зв'язку»**: банер з текстом помилки (напр. `ES.GetStatus: no response from 192.168.1.50:30000 within 4s`), відлік до наступної спроби, кнопка «Повторити зараз», підказки, що перевірити. Останні отримані дані лишаються на екрані з позначкою «застарілі». Порожнього вікна, як у MarsTip, не буває.
- Автооновлення (типово кожні 15 с), експоненційна затримка повторів при збоях (до 60 с).
- **Українська та англійська** мови, темна тема.
- **Демо-режим** із вбудованим симулятором і окремий **мок-сервер** `npm run mock` — можна запускати та перевіряти без справжньої батареї.
- Журнал у вікні та у файлі `%APPDATA%\marstek-monitor\marstek-monitor.log`.

Застосунок **лише читає** дані (методи `*.GetStatus`, `ES.GetMode`, `Marstek.GetDevice`); він нічого не змінює в налаштуваннях батареї.

## Як увімкнути Local API (Open API) у застосунку Marstek

1. Батарея має бути підключена до домашньої мережі (Wi‑Fi або Ethernet) і прив'язана до вашого акаунта в застосунку **Marstek**.
2. У застосунку відкрийте пристрій → налаштування пристрою → пункт **Open API / Local API** (назва може трохи відрізнятися залежно від версії застосунку та прошивки).
3. Увімкніть його і залиште **UDP-порт 30000** (за специфікацією можна обрати інший, але більшість інтеграцій і частина прошивок працюють лише з 30000).
4. Бажано закріпити за батареєю постійну IP-адресу в роутері (DHCP reservation).

Якщо такого пункту немає — оновіть прошивку батареї через застосунок Marstek: Local API з'явився в нових версіях прошивки.

> Увага (з документації Marstek): увімкнення Open API може вимикати деякі вбудовані функції пристрою, щоб уникнути конфліктів команд.

## Запуск

Потрібен Node.js 18+ (перевірено на Node 26, Electron 44).

```bash
npm install
```

```bash
npm start
```

Перший запуск покаже екран «Підключіть батарею Marstek» з трьома варіантами: **Знайти пристрої**, **Ввести IP**, **Демо-режим**.

Запуск одразу в демо-режимі (вбудований симулятор Venus D):

```bash
npm run demo
```

### Мок-сервер (фейкова батарея)

Окремий процес, що відповідає як справжній пристрій (усі методи з документації, реалістичні змінні значення, помилка `-32601` для непідтримуваних методів):

```bash
npm run mock
```

Параметри: `node src/simulator.js --port 30000 --host 0.0.0.0 --model VenusE --fw 155 --gap 800 --drop 0.2 --silent`

- `--model "VenusE 3.0" --fw 148` — поводиться як реальна VenusE 3.0 (без `bat_power` у `ES.GetStatus`);
- `--gap 800` — ігнорує запити, що прийшли раніше ніж через 800 мс після попередньої відповіді (як справжній пристрій);
- `--drop 0.2` — губить 20 % запитів;
- `--silent` — не відповідає взагалі (сценарій тайм-ауту, як у MarsTip з `os error 10060`).

Мок можна запустити на іншому ПК у мережі — тоді його знайде звичайний пошук пристроїв. На тому ж ПК вкажіть у налаштуваннях IP `127.0.0.1` (або просто використайте демо-режим).

### Тести

```bash
npm test
```

Наскрізні перевірки клієнта та монітора проти симулятора (без Electron): читання даних, `-32601`, тайм-аут, пошук, перехід онлайн → офлайн → відновлення, втрата пакетів, пауза між запитами, масштабування значень, оцінка `bat_power`.

## Збірка Windows .exe

```bash
npm run dist
```

У теці `dist/` з'являться:

- `Marstek Monitor Setup 0.1.0.exe` — інсталятор (NSIS);
- `MarstekMonitor-0.1.0-portable.exe` — портативна версія без встановлення.

Збірка не підписана, тому Windows SmartScreen може попередити при першому запуску («Докладніше» → «Виконати в будь-якому разі»).

## Налаштування

| Поле | Типово | Опис |
|---|---|---|
| IP-адреса батареї | — | IPv4 пристрою |
| UDP-порт пристрою | 30000 | Порт, заданий у застосунку Marstek |
| Інтервал опитування | 15 с | Мінімум 3 с. Один цикл опитування — це 4–6 запитів з паузою ≈1 с між ними |
| Тайм-аут відповіді | 4 с | Скільки чекати відповіді на один запит |
| Локальний порт | `auto` | `auto` = спершу порт пристрою (30000), якщо зайнятий — випадковий; `0` = завжди випадковий |
| Демо-режим | вимк. | Вбудований симулятор замість батареї |

Файли: `%APPDATA%\marstek-monitor\settings.json` і `marstek-monitor.log`.

## Якщо немає зв'язку

1. Local API увімкнено в застосунку Marstek, порт збігається.
2. ПК і батарея в одній підмережі (не гостьова Wi‑Fi, без ізоляції клієнтів у роутері).
3. IP батареї не змінився.
4. Брандмауер Windows дозволяє UDP для «Marstek Monitor» / Electron (при першому запуску Windows може запитати дозвіл — дозвольте для приватних мереж).
5. Подивіться журнал (внизу вікна) — там точний метод і причина помилки.

## Особливості протоколу, знайдені на справжньому пристрої

Перевірено на **VenusE 3.0, прошивка 148**:

- **Пристрій ігнорує запит, що надходить одразу після попередньої відповіді.** Без паузи кожен другий запит закінчується тайм-аутом; з паузою 1 с — усі успішні. Тому клієнт надсилає запити строго по одному з паузою ≥1 с (`minGapMs`), а при тайм-ауті в онлайн-стані повторює запит один раз. Найімовірніше, саме через відсутність паузи MarsTip отримував тайм-аути.
- **`ES.GetStatus` не містить `bat_power`.** Тоді потужність батареї оцінюється з AC-боку: `pv − ongrid − offgrid` і показується зі знаком «≈» та поясненням.
- `bat_capacity` уже в Wh, `bat_temp` — у °C (коефіцієнти з HA-інтеграції для HW 3.0 / fw ≥ 139 тут не підходять). Для старих прошивок HW 2.0 (< 154, де `bat_power` в деціватах тощо) застосовується таблиця масштабів з HA-інтеграції, а ємність і температура додатково перевіряються на правдоподібність (ємність ≈ SOC × номінал).
- `EM.GetStatus` повертає також поля `input_energy` / `output_energy`, яких немає в документації.
- `PV.GetStatus` на Venus E → помилка `-32601 Method not found` (PV є лише у Venus D).

Знаки: `bat_power` > 0 — заряд, < 0 — розряд (як в HA-інтеграції); CT `total_power` > 0 — споживання з мережі, < 0 — віддача.

## Джерела протоколу

- Marstek Device Open API, Rev 1.0 (2025‑08‑09) — PDF лежить у репозиторії MarsTip: <https://github.com/jsys/marstip/blob/main/MarstekDeviceOpenApi.pdf>
- Home Assistant інтеграція: <https://github.com/jaapp/ha-marstek-local-api> (паузи між запитами, масштабування за прошивкою, прив'язка до порту 30000)
- MarsTip: <https://github.com/jsys/marstip>

Використані методи: `Marstek.GetDevice`, `ES.GetStatus`, `Bat.GetStatus`, `ES.GetMode`, `EM.GetStatus`, `PV.GetStatus`, `Wifi.GetStatus`.

## Структура

```
src/
  main.js        Electron main: вікно, IPC, налаштування, журнал, демо-симулятор
  preload.js     безпечний міст до UI (contextIsolation, sandbox)
  marstek.js     UDP JSON-RPC клієнт + broadcast-пошук
  monitor.js     цикл опитування, стан online/offline/connecting, повтори
  scaling.js     масштабування значень за моделлю/прошивкою
  simulator.js   фейковий пристрій (мок-сервер / демо)
  renderer/      UI: index.html, app.js, i18n.js, styles.css
test/client.test.js
```

---

## English summary

Electron desktop app that monitors Marstek Venus C/D/E batteries over the LAN using the Marstek Open API (JSON-RPC over UDP port 30000): broadcast discovery plus manual IP, dashboard (SOC, battery/grid/PV power, mode, temperature, energy counters), clear offline state with error text, retry countdown and "Retry now", Ukrainian/English UI, dark theme, built-in demo mode and a standalone mock device (`npm run mock`).

- Enable **Open API / Local API** for the device in the Marstek app (port 30000).
- `npm install`, `npm start` (or `npm run demo`), `npm test`, `npm run dist` for a Windows installer + portable exe in `dist/`.
- Real-device findings (VenusE 3.0, fw 148): needs ~1 s between requests (otherwise every other request is dropped), `ES.GetStatus` has no `bat_power` (estimated from AC power instead), `bat_capacity` is already in Wh.
