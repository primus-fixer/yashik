# Ящик

Почтовый клиент для Windows и Android: все ящики в одном месте — Яндекс, Gmail, Mail.ru и любой с IMAP, письма
в зашифрованной базе на устройстве, без сторонних серверов. План и этапы — [docs/plan.md](docs/plan.md).

Приложение на общем модуле [kit](https://github.com/primus-fixer/kit) 0.12.1: Tauri 2, React и Rust,
Windows и Android. Из kit — вход по PIN-коду, отпечатку и Windows Hello, зашифрованная база с журналом
записей, обмен по Wi‑Fi и через облако (Яндекс Диск, свой сервер WebDAV), общий интерфейс и сборки.

## Устройство

| Папка | Что там |
|---|---|
| `crates/yashik-core` | Ядро: записи и чем «Ящик» отличается от других приложений на kit — название, порты, метки, имена файлов (`src/lib.rs`); ящики и службы (`src/account.rs`), вход и папки по IMAP (`src/imap.rs`), таблицы писем и цепочки (`src/maildb.rs`), загрузка писем и писем целиком заранее (`src/mailsync.rs`), новые письма сразу — IMAP IDLE (`src/idle.rs`), действия с письмами на сервере (`src/remote.rs`), очередь действий без связи (`src/queue.rs`), «отложить» и «отправить позже» (`src/later.rs`), архив ящика (`src/archive.rs`), резервная копия — формат kit, снимок базы и восстановление (`src/backup.rs`), инструменты коннектора для Claude (`src/mcp.rs`), рассылки — как узнать и как отписаться (`src/lists.rs`), шифрование OpenPGP — ключи, Autocrypt, PGP/MIME, подтверждение ключей (`src/crypt.rs`), перенос ключа письмом — Autocrypt Setup Message (`src/setup.rs`), подписи и шаблоны (`src/templates.rs`), журнал обращений Claude (`src/journal.rs`), автонастройка серверов по адресу (`src/autoconfig.rs`), разбор письма, безопасный HTML и старые кодировки (`src/letter.rs`), новое письмо, ответ, пересылка и отправка по SMTP (`src/compose.rs`), вложения нового письма до отправки (`src/files.rs`), правила поиска — словоформы, транслит, раскладка (`src/search.rs`) |
| `app/src-tauri` | Приложение Tauri: открытие базы, вход, обмен, команды экранов (`src/lib.rs`), ящики и проверка почты в фоне (`src/mail.rs`), уведомления и трей — значок, меню и автозапуск из kit (`src/background.rs`), почта в фоне на Android — проверка без окна через JNI (`src/android_bg.rs`) и её Android-часть: служба, проверка раз в 15 минут, уведомления (`plugins/mail-bg`), архив — файлы и выбор архива (`src/archive.rs`), резервные копии — пароль копий, папка, автокопии, восстановление из файла (`src/backup.rs`), коннектор для Claude (`src/claude.rs`), письмо, вложения и отправка (`src/letters.rs`), ключи шифрования, их подтверждение и перенос письмом (`src/keys.rs`), подписи и шаблоны (`src/texts.rs`), строки ключей (`src/names.rs`) |
| `app/src` | Экраны (React): папки «Входящие», «Рассылки», «Отправленные», «Черновики», «Спам», «Корзина» с поиском под названием — фильтры, «везде», поиск на сервере, выбор нескольких писем и действия с ними (`screens/Folder.tsx`), письмо и цепочка — поверх списка или рядом с ним (`screens/Letter.tsx`, `App.tsx`), перенос в папку (`screens/MovePicker.tsx`), клавиши на компьютере и подсказка «Клавиши» (`keys.ts`, `screens/Keys.tsx`), рассылка письма и «Отписаться» (`screens/ListBand.tsx`), «Зашифровано» и подпись (`screens/SealBand.tsx`), перенос ключа из другой программы в письме (`screens/SetupBand.tsx`), новое письмо, оформление, шаблоны и «отправить позже» (`screens/Compose.tsx`, `screens/Editor.tsx`, `rich.ts`, `screens/When.tsx`), «Папки» со своими папками ящиков (`screens/Folders.tsx`), «Настройки» (ящики, уведомления, рассылки, подписи и шаблоны, шифрование, место на устройстве, архив ящиков, Claude, вид — расцветка, тема и где открывается письмо, вход, обмен по Wi‑Fi, облако, резервная копия — `screens/Backup.tsx`) |

Записи лежат в хранилище kit (`kit_core::store`): `store.put(вид, номер, &значение)`, `get`, `list`,
`delete`. Каждое изменение попадает в журнал и само уходит на другие устройства — по Wi‑Fi и через облако.
Свои таблицы, которым не нужен обмен, приложение заводит в той же базе через `store.conn()`.

## Строки, которые нельзя менять после выпуска

Название латиницей (`yashik`), строки ключей в `app/src-tauri/src/names.rs`, порты, метки и имена файлов
в `crates/yashik-core/src/lib.rs`, `identifier` в `app/src-tauri/tauri.conf.json`. С другими строками
устройства не откроют свою базу, перестанут узнавать друг друга, облако и копии — открываться. Это
закреплено проверками `strings_are_kept` и `key_names_are_kept`.

## Разработка

```
cd app
npm install
npm run tauri dev      # приложение
npm run dev            # демо в браузере, без Tauri: данные в памяти
```

Проверки:

```
cargo test
cd app && npm run build
```

Проверки почты ходят на настоящие серверы: IMAP — `pymap` с ящиком-образцом в памяти и Dovecot (для
CONDSTORE, проверка сама запускает его на свободном порте; подходят 2.3 и 2.4 — настройки пишутся под
версию), SMTP — `aiosmtpd`, который складывает
отправленные письма в папку; шифрование проверяется ещё и с GnuPG (`gpg`). Без них эти проверки
пропускаются; чтобы прогнать их, поставьте серверы и укажите пути:

```
python3 -m venv /tmp/pymap && /tmp/pymap/bin/pip install pymap aiosmtpd
sudo apt install dovecot-imapd gnupg
YASHIK_PYMAP=/tmp/pymap/bin/pymap YASHIK_AIOSMTPD=/tmp/pymap/bin/python YASHIK_DOVECOT=/usr/sbin/dovecot cargo test
```

## Сборки

Установщик для Windows и APK для Android собираются после слияния в `main` и по кнопке (Actions →
Сборки → Run workflow) общими сценариями kit. Чтобы APK ставился поверх прежнего, в секретах репозитория
нужны `ANDROID_KEYSTORE` (файл ключа в base64), `ANDROID_KEYSTORE_PASSWORD` и, если псевдоним ключа не
`yashik`, `ANDROID_KEY_ALIAS`; без них собирается отладочный APK. Свою донастройку Android-проекта
(«Поделиться», виджеты, службы) приложение кладёт в `scripts/android-patch.sh` — её вызовет сборка.

## Иконка

Исходник — `app/app-icon.svg` (лоток для писем). Пересобрать иконки: в `app/` выполнить
`npx tauri icon app-icon.svg -o src-tauri/icons` (лишние файлы для Microsoft Store и iOS можно не брать).

## Откуда взялось

Создано заготовкой kit (`scripts/new-app.py`), kit 0.12.0.
