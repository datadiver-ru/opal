// English UI. The key is the Russian text exactly as in the code (see i18n.dart),
// placeholders {name} must match. Check with: python tools/check-i18n.py

const en = <String, String>{
  // Common
  'Опал': 'Opal',
  'ОПАЛ': 'OPAL',
  'Отмена': 'Cancel',
  'Сохранить': 'Save',
  'Удалить': 'Delete',
  'Убрать': 'Remove',
  'Закрыть': 'Close',
  'Отправить': 'Send',
  'Вставить': 'Paste',
  'Готово': 'Done',
  'Назад': 'Back',
  'Открыть': 'Open',
  'Создать': 'Create',
  'Переименовать': 'Rename',
  'Пригласить': 'Invite',
  'Фото': 'Photo',
  'Видео': 'Video',
  'Сообщение': 'Message',
  'Мосты': 'Bridges',
  'Настройки': 'Settings',
  'О контакте': 'About contact',
  'Не получилось: {e}': 'That didn\'t work: {e}',
  'Не удалось открыть файл': 'Couldn\'t open the file',
  'Камера недоступна': 'Camera unavailable',

  // Startup
  'Опал не запустился:\n{e}': 'Opal failed to start:\n{e}',
  'Опал пока работает на Windows и Android': 'Opal currently runs on Windows and Android',
  'пустой ответ движка': 'empty response from the engine',

  // Easter egg
  'Кира': 'Kira',
  'Кира на страже. Её никто не видит — и тебя тоже.': 'Kira is on guard. Nobody sees her — or you.',

  // Background notifications
  'Новое сообщение от {name}': 'New message from {name}',
  '{n} {messages} от {name}': '{n} {messages} from {name}',
  '{n} {messages} из {chats} чатов': '{n} {messages} in {chats} chats',
  'контакта': 'a contact',
  'Новое сообщение': 'New message',
  'Открыть Опал': 'Open Opal',
  'Выйти из Опала': 'Quit Opal',

  // Auto-lock
  'выключена': 'off',
  'через 1 минуту': 'after 1 minute',
  'через 5 минут': 'after 5 minutes',
  'через 15 минут': 'after 15 minutes',
  'через 1 час': 'after 1 hour',
  'через {n} мин': 'after {n} min',

  // Disappearing messages timer
  'выключено': 'off',
  '5 минут': '5 minutes',
  '1 час': '1 hour',
  '8 часов': '8 hours',
  '1 день': '1 day',
  '1 неделя': '1 week',
  '30 дней': '30 days',
  '{n} мин': '{n} min',
  '5м': '5m',
  '1ч': '1h',
  '8ч': '8h',
  '1д': '1d',
  '1н': '1w',
  '30д': '30d',
  'Вы выключили исчезающие сообщения': 'You turned off disappearing messages',
  'Вы включили исчезающие сообщения: {timer}': 'You turned on disappearing messages: {timer}',
  'Собеседник выключил исчезающие сообщения': 'Your contact turned off disappearing messages',
  'Собеседник включил исчезающие сообщения: {timer}': 'Your contact turned on disappearing messages: {timer}',
  'Вы: ': 'You: ',

  // Network
  'В сети': 'Online',
  'Подключение': 'Connecting',
  'Подключение {percent}%': 'Connecting {percent}%',
  'Нет связи': 'No connection',
  'сообщения подождут': 'messages will wait',
  'Запуск Tor': 'Starting Tor',
  'Tor напрямую': 'Tor direct',
  'напрямую, без Tor': 'direct, without Tor',
  'Похоже, VPN не пропускает Tor': 'Your VPN seems to block Tor',
  'Выберите в VPN другой сервер или ненадолго выключите его. Опал и без VPN ходит только через Tor — ни собеседники, ни релеи вашего адреса не увидят.':
      'Pick another server in your VPN or turn it off for a while. Even without a VPN, Opal only goes through Tor — '
      'neither your contacts nor the relays will see your address.',
  'Обхожу блокировку': 'Getting around a block',
  'Похоже, Tor здесь закрыт, и Опал подключается через мост. В первый раз это может занять пару минут, потом — быстрее.':
      'Tor seems to be blocked here, so Opal is connecting through a bridge. The first time this can take a couple of '
      'minutes, then it gets faster.',
  'Пока не получается подключиться': 'Can\'t connect yet',
  'Опал перепробовал встроенные обходы блокировок и скоро попробует снова. Если так и не выйдет — нажмите здесь: можно добавить свой мост.':
      'Opal has tried all built-in ways around blocking and will try again soon. If it still fails, tap here: you can '
      'add your own bridge.',

  // Errors
  'Что-то пошло не так: {e}': 'Something went wrong: {e}',
  'Неверный PIN': 'Wrong PIN',
  'Срок приглашения истёк — попросите новое': 'This invite has expired — ask for a new one',
  'Это не похоже на приглашение Опала. Проверьте, что ссылка скопирована целиком':
      'This doesn\'t look like an Opal invite. Check that the whole link was copied',
  'Сообщение слишком длинное': 'The message is too long',
  'Пустое сообщение': 'The message is empty',
  'Контакт не найден': 'Contact not found',
  'Ключ устройства не подходит: {message}': 'The device key doesn\'t fit: {message}',
  'Строка моста не подходит: {message}': 'Invalid bridge line: {message}',
  'PIN под принуждением должен отличаться от обычного': 'The duress PIN must differ from your regular PIN',
  'Файл больше 20 МБ': 'The file is larger than 20 MB',
  'Пока можно отправлять только видео MP4 или MOV — так снимает камера телефона':
      'For now only MP4 or MOV videos can be sent — that\'s what phone cameras record',
  'Файл повреждён или не открывается': 'The file is damaged or won\'t open',
  'Выберите страну — по ней Tor Project подбирает мосты': 'Pick a country — Tor Project chooses bridges by it',
  'Опал ещё не подключился к Tor. Попробуйте, когда камень засветится':
      'Opal isn\'t connected to Tor yet. Try again when the stone lights up',
  'Не получилось связаться: {message}': 'Couldn\'t get through: {message}',
  'Нет разрешения на камеру. Его можно дать в настройках телефона: Приложения → Опал → Разрешения':
      'No camera permission. You can grant it in phone settings: Apps → Opal → Permissions',

  // Media
  'Видео длиннее полутора минут. Пока Опал отправляет видео до 1,5 минуты':
      'The video is longer than a minute and a half. For now Opal sends videos up to 1.5 minutes',
  'Видео больше 20 МБ даже после сжатия. Попробуйте покороче':
      'The video is over 20 MB even after compression. Try a shorter one',
  'Не удалось прочитать файл': 'Couldn\'t read the file',
  'Файл слишком большой для фото': 'The file is too large for a photo',
  'Это не похоже на картинку, которую можно открыть': 'This doesn\'t look like an image that can be opened',
  'Не удалось раскодировать картинку': 'Couldn\'t decode the image',
  'Изображения': 'Images',
  'Фото для отправки': 'Photo to send',
  'Ещё загружается: {percent}%': 'Still loading: {percent}%',
  'Видео пока смотрится только в Опале на телефоне': 'For now videos can only be watched in Opal on a phone',
  'Файл недоступен': 'File unavailable',
  'Уйдёт новая копия фото: без места съёмки, даты, модели телефона и других метаданных.':
      'A fresh copy of the photo will be sent: without location, date, phone model or other metadata.',
  'Видео сжато до 720p, место съёмки, дата и модель телефона удалены. {size} через Tor — это может занять несколько минут.':
      'The video is compressed to 720p, location, date and phone model are removed. {size} over Tor — this may take '
      'a few minutes.',
  'Подпись': 'Caption',

  // Dates
  'вчера': 'yesterday',
  'сегодня': 'today',
  'с сегодняшнего дня': 'since today',
  'со вчерашнего дня': 'since yesterday',
  'с {s}': 'since {s}',

  // Bridges
  'Россия': 'Russia',
  'Беларусь': 'Belarus',
  'Казахстан': 'Kazakhstan',
  'Узбекистан': 'Uzbekistan',
  'Туркменистан': 'Turkmenistan',
  'Иран': 'Iran',
  'Китай': 'China',
  'Турция': 'Turkey',
  'США': 'USA',
  'Германия': 'Germany',
  'не определилась': 'not detected',
  'Страна сохранена. Опал учтёт её со следующего запуска': 'Country saved. Opal will use it from the next start',
  'Для этой страны Tor Project особых мостов не выдаёт — обычно хватает встроенных':
      'Tor Project has no special bridges for this country — the built-in ones are usually enough',
  'Получено мостов: {n}. Если сейчас Опал на медленном мосту — перейдёт на новый сам':
      'Bridges received: {n}. If Opal is on a slow bridge right now, it will switch to a new one by itself',
  'Ещё не получал. Опал спросит сам, когда подключится через мост.':
      'None yet. Opal will ask by itself once it connects through a bridge.',
  'Для этой страны особые мосты не понадобились ({day}.{month}).':
      'No special bridges were needed for this country ({day}.{month}).',
  'Есть свежие: WebTunnel — {wt}, obfs4 — {o4} (получены {day}.{month}). Опал пробует их раньше встроенных.':
      'Fresh ones available: WebTunnel — {wt}, obfs4 — {o4} (received {day}.{month}). Opal tries them before the '
      'built-in ones.',
  'Обход блокировок': 'Getting around blocks',
  'Ничего настраивать не нужно. Опал сам выбирает путь: Tor напрямую или встроенные мосты Snowflake, meek и obfs4. А когда он подключён через мост, раз в несколько дней спрашивает у Tor Project мосты, которые сейчас работают в вашей стране, и сам переходит на более быстрый — как Tor Browser. Запрос идёт через Tor: сервис не видит, кто спрашивает.':
      'Nothing to set up. Opal picks the way by itself: Tor directly or the built-in Snowflake, meek and obfs4 '
      'bridges. And while it\'s connected through a bridge, every few days it asks Tor Project for bridges that work '
      'in your country right now and moves to a faster one on its own — like Tor Browser. The request goes over Tor: '
      'the service can\'t see who is asking.',
  'Страна: ': 'Country: ',
  'как на устройстве — {country}': 'same as the device — {country}',
  'Спрашиваю у Tor Project…': 'Asking Tor Project…',
  'Получить свежие мосты сейчас': 'Get fresh bridges now',
  'Свои мосты убраны': 'Your bridges were removed',
  'Сохранено — подключаюсь через ваш мост': 'Saved — connecting through your bridge',
  'Сохранено. Мост пригодится при следующем подключении': 'Saved. The bridge will be used on the next connection',
  'Свой мост — для продвинутых': 'Your own bridge — for advanced users',
  'Нужен, только если не помогает ничего из встроенного. Мост — непубличный вход в сеть Tor; тот, что знаете только вы (например, от друга), блокируют реже всего. Опал пробует ваши мосты раньше всех остальных.':
      'Only needed if nothing built-in helps. A bridge is a non-public entrance to the Tor network; one that only you '
      'know (say, from a friend) is the least likely to be blocked. Opal tries your bridges before all others.',
  'По одному мосту на строку. Слово «Bridge» в начале можно оставить.':
      'One bridge per line. The word “Bridge” at the start can stay.',
  'Где взять мост': 'Where to get a bridge',
  'Выберите тип «WebTunnel» — он выглядит как обычный сайт и проходит почти везде. Сайт попросит решить капчу.':
      'Choose the “WebTunnel” type — it looks like an ordinary website and gets through almost everywhere. The site '
      'will ask you to solve a captcha.',
  'Официальный бот Tor Project: напишите ему и следуйте подсказкам — пришлёт мосты.':
      'The official Tor Project bot: message it and follow the prompts — it will send bridges.',
  'Письмо с адреса Gmail или Riseup — в ответ придут мосты.': 'Email from a Gmail or Riseup address — bridges come back in reply.',
  'От друга': 'From a friend',
  'Если у знакомого есть свой мост — это лучший вариант: о нём не знает никто.':
      'If someone you know runs their own bridge, that\'s the best option: nobody else knows about it.',

  // Chat
  'Копировать текст': 'Copy text',
  'Отменить отправку': 'Cancel sending',
  'Файл исчезнет и у вас, и у собеседника': 'The file will disappear for both you and your contact',
  'Удалить у меня': 'Delete for me',
  'Удалить у всех': 'Delete for everyone',
  'Сообщение исчезнет и у собеседника, когда его Опал будет в сети':
      'The message will disappear for your contact too, once their Opal is online',
  'Текст скопирован': 'Text copied',
  'Исчезающие сообщения': 'Disappearing messages',
  'Исчезающие сообщения: {timer}': 'Disappearing messages: {timer}',
  'Новые сообщения сотрутся у обоих через выбранное время: ваши — после отправки, входящие — после получения. Собеседник увидит, что вы сменили таймер.':
      'New messages will be erased for both of you after the chosen time: yours after sending, incoming ones after '
      'receiving. Your contact will see that you changed the timer.',
  'Выключено': 'Off',
  'подключаемся к релеям…': 'connecting to relays…',
  '{route} · релеев на связи: {relays}': '{route} · relays online: {relays}',
  'Сообщений пока нет': 'No messages yet',
  'Фото или видео': 'Photo or video',

  // Chat list
  'Закрыть на замок': 'Lock',
  'ЖДУТ ОТВЕТА': 'AWAITING REPLY',
  'Связь через Tor есть — сообщения уходят': 'Connected through Tor — messages are going out',
  'Подключаемся к Tor. Сообщения встанут в очередь и уйдут сами':
      'Connecting to Tor. Messages will queue up and go out by themselves',
  'Связи нет. Сообщения ждут в очереди': 'No connection. Messages are waiting in the queue',
  'Новый контакт': 'New contact',
  'приглашение действует до {date} {time}': 'invite valid until {date} {time}',
  'У меня есть приглашение': 'I have an invite',
  'Пока никого': 'Nobody here yet',
  'В Опале нет поиска людей. Пригласите человека: покажите ему QR-код или передайте ссылку.':
      'Opal has no people search. Invite someone: show them the QR code or send them the link.',
  'Выберите переписку': 'Choose a conversation',
  'В очереди — уйдёт, как только будет связь': 'Queued — will go out as soon as there\'s a connection',
  'Доставлено на релей': 'Delivered to a relay',
  'Не удалось отправить за неделю': 'Couldn\'t be sent within a week',

  // Contact
  'Имя видно только вам': 'Only you see the name',
  'Удалить «{name}»?': 'Delete “{name}”?',
  'Контакт и вся переписка с ним исчезнут с этого устройства без возможности восстановления. У собеседника его копия переписки останется.':
      'The contact and the whole conversation will be removed from this device for good. Your contact keeps their '
      'copy of the conversation.',
  'в контактах {since}': 'in contacts {since}',
  'КОД БЕЗОПАСНОСТИ': 'SAFETY CODE',
  'Сверьте эти цифры с собеседником при встрече или голосом. Если у обоих одинаковые — между вами никого нет и переписку читаете только вы двое.':
      'Compare these digits with your contact in person or by voice. If they match on both sides, nobody is in '
      'between and only the two of you can read the conversation.',
  'Удалить контакт и переписку': 'Delete contact and conversation',

  // Welcome and PIN
  'PIN — хотя бы 4 знака': 'PIN must be at least 4 characters',
  'PIN не совпадает': 'PINs don\'t match',
  'Без PIN?': 'No PIN?',
  'Тогда любой, кто откроет этот компьютер или телефон под вашей учётной записью, увидит переписку. PIN можно поставить позже в настройках.':
      'Then anyone who opens this computer or phone under your account will see your conversations. You can set a '
      'PIN later in Settings.',
  'Да, без PIN': 'Yes, no PIN',
  'Переписка, которая не оставляет следов': 'Conversations that leave no trace',
  'Без телефона, почты и аккаунта. Контакты — только по личному приглашению.':
      'No phone number, email or account. Contacts by personal invite only.',
  'Сообщения шифруются на устройстве и идут через Tor. Своих серверов у Опала нет.':
      'Messages are encrypted on your device and travel through Tor. Opal has no servers of its own.',
  'Честно: от того, кто держит в руках ваш разблокированный телефон, Опал не защитит.':
      'To be honest: Opal can\'t protect you from someone holding your unlocked phone.',
  'Начать': 'Get started',
  'Придумайте PIN': 'Choose a PIN',
  'Им открывается переписка. Забудете — восстановить нельзя: копий нигде нет.':
      'It opens your conversations. If you forget it, there\'s no recovery: no copies exist anywhere.',
  'Ещё раз': 'Once more',
  'Продолжить без PIN': 'Continue without PIN',
  'Открываем камень…': 'Opening the stone…',

  // Invites
  'Как назовёте контакт? Имя видно только вам': 'What will you call this contact? Only you see the name',
  'Кого приглашаете? Имя увидите только вы — собеседнику оно не передаётся.':
      'Who are you inviting? Only you will see the name — it isn\'t sent to the other person.',
  'Имя, например «Аня»': 'Name, e.g. “Anna”',
  'Создать приглашение': 'Create invite',
  'Для «{name}»': 'For “{name}”',
  'Действует до {date} {time} и срабатывает один раз.': 'Valid until {date} {time} and works once.',
  'Скопировать ссылку': 'Copy link',
  'Ссылка скопирована. Через минуту Опал уберёт её из буфера': 'Link copied. Opal will clear it from the clipboard in a minute',
  'Лучше всего показать QR при встрече. Ссылку передавайте только тому, кому доверяете: кто первым ответит на приглашение — тот и станет контактом.':
      'Showing the QR in person is best. Send the link only to someone you trust: whoever answers the invite first '
      'becomes the contact.',
  'Ждём ответа…': 'Waiting for a reply…',
  'Привет! Это я.': 'Hi! It\'s me.',
  'Это не QR-приглашение Опала. Попросите показать код из «Пригласить»':
      'This isn\'t an Opal QR invite. Ask them to show the code from “Invite”',
  'Вставьте ссылку-приглашение': 'Paste the invite link',
  'Напишите первое сообщение — оно и есть ответ на приглашение': 'Write a first message — it is the answer to the invite',
  'Это приглашение уже принято — сообщение ушло в тот же чат':
      'This invite was already accepted — the message went to the same chat',
  'Принять приглашение': 'Accept invite',
  'Сканировать QR': 'Scan QR',
  'или вставьте ссылку': 'or paste the link',
  'Как назовёте контакт': 'What will you call this contact',
  'Первое сообщение': 'First message',
  'Первое сообщение — это и есть ответ: по нему пригласивший узнает, что вы на связи.':
      'The first message is the answer: it lets the person who invited you know you\'re here.',
  'Ответить': 'Reply',

  // Settings
  'ЗАЩИТА': 'PROTECTION',
  'Сменить PIN': 'Change PIN',
  'Поставить PIN': 'Set PIN',
  'или убрать его': 'or remove it',
  'сейчас переписка открывается без PIN': 'conversations currently open without a PIN',
  'PIN под принуждением': 'Duress PIN',
  'второй PIN: молча стирает всё и открывает пустой Опал': 'a second PIN: silently erases everything and opens an empty Opal',
  'сначала поставьте обычный PIN': 'set a regular PIN first',
  'Автоблокировка': 'Auto-lock',
  '{after} без дела — в окне и в свёрнутом': '{after} idle — open or minimized',
  'Значок на экране': 'Home screen icon',
  'Опал может выглядеть как «Калькулятор» или «Заметки»': 'Opal can look like “Calculator” or “Notes”',
  'СЕТЬ': 'NETWORK',
  'Опал всегда выходит в сеть через Tor': 'Opal always goes online through Tor',
  'путь: {detail} · всегда через Tor': 'route: {detail} · always through Tor',
  'обход блокировок — работает сам': 'getting around blocks — works by itself',
  'В ФОНЕ': 'IN THE BACKGROUND',
  'Получать сообщения в фоне': 'Receive messages in the background',
  'Опал остаётся на связи и с закрытым окном — будет тихое уведомление «Опал на связи». В уведомлениях о сообщениях нет текста, а на экране блокировки — и имени':
      'Opal stays online even with the window closed — there will be a quiet “Opal is online” notification. Message '
      'notifications carry no text, and on the lock screen no name either',
  'Закрытое окно прячется в трей (у часов), и Опал остаётся на связи. Выйти совсем — из меню значка. В уведомлениях нет ни текста, ни имён':
      'Closing the window hides Opal in the tray (by the clock), and it stays online. To quit completely, use the '
      'icon\'s menu. Notifications show neither text nor names',
  'ЗВУКИ': 'SOUNDS',
  'Входящие сообщения': 'Incoming messages',
  'тихий перезвон камня, пока Опал открыт': 'a soft stone chime while Opal is open',
  'Звук печати': 'Typing sound',
  'лёгкий стук камешков, когда пишете сообщение': 'light pebble taps while you type',
  'ЯЗЫК': 'LANGUAGE',
  'Язык интерфейса': 'Interface language',
  'как в системе — {lang}': 'same as the system — {lang}',
  'Как в системе': 'Same as the system',
  'ДАННЫЕ': 'DATA',
  'Расколоть камень': 'Shatter the stone',
  'стереть все контакты, переписку и ключи с этого устройства': 'erase all contacts, conversations and keys from this device',
  'О ПРИЛОЖЕНИИ': 'ABOUT',
  'Опал 0.1': 'Opal 0.1',
  'Бесплатный и открытый, Apache-2.0. Без серверов, без аккаунтов, без рекламы.':
      'Free and open, Apache-2.0. No servers, no accounts, no ads.',
  'Если Опалом не пользуются, он запрётся и попросит PIN. Пока он заперт, новые сообщения ждут на релеях и придут после входа.':
      'If Opal isn\'t used, it locks itself and asks for the PIN. While it\'s locked, new messages wait on the relays '
      'and arrive after you unlock.',
  'Выключена': 'Off',
  'Расколоть камень?': 'Shatter the stone?',
  'Все контакты, переписка и ключи будут уничтожены на этом устройстве. Восстановить их нельзя — копий нигде нет. Собеседники вас больше не найдут, пока вы не обменяетесь новыми приглашениями.':
      'All contacts, conversations and keys on this device will be destroyed. They can\'t be restored — no copies '
      'exist anywhere. Your contacts won\'t find you again until you exchange new invites.',
  'Уничтожить всё': 'Destroy everything',
  'Новый PIN не совпадает': 'New PINs don\'t match',
  'PIN убран': 'PIN removed',
  'PIN сохранён': 'PIN saved',
  'Текущий PIN': 'Current PIN',
  'Новый PIN': 'New PIN',
  'Новый PIN ещё раз': 'New PIN again',
  'Убрать PIN': 'Remove PIN',
  'Введите обычный PIN': 'Enter your regular PIN',
  'PIN под принуждением не совпадает': 'Duress PINs don\'t match',
  'PIN под принуждением убран': 'Duress PIN removed',
  'PIN под принуждением сохранён': 'Duress PIN saved',
  'Если вас заставят открыть Опал, введите этот PIN вместо обычного. Опал молча расколет камень — сотрёт все контакты, переписку и ключи — и откроется пустым, будто им ещё не пользовались. Дальше он будет открываться этим PIN.\n\nВернуть стёртое нельзя. По файлам Опала не понять, задан ли такой PIN.':
      'If you\'re forced to open Opal, enter this PIN instead of the regular one. Opal will silently shatter the '
      'stone — erase all contacts, conversations and keys — and open empty, as if it had never been used. From then '
      'on it opens with this PIN.\n\nWhat\'s erased can\'t be brought back. Opal\'s files don\'t reveal whether such '
      'a PIN is set.',
  'Обычный PIN': 'Regular PIN',
  'PIN под принуждением ещё раз': 'Duress PIN again',
  'Калькулятор': 'Calculator',
  'Заметки': 'Notes',
  'Значок сменится через несколько секунд': 'The icon will change in a few seconds',
  'Меняются значок и подпись на домашнем экране и в недавних приложениях, а под маскировкой уведомления пишут «Новое уведомление» без имён. В настройках телефона (список приложений) Опал всё равно виден под своим именем — так устроен Android.':
      'The icon and label change on the home screen and in recent apps, and while disguised, notifications say “New '
      'notification” without names. In phone settings (the app list) Opal is still shown under its own name — that\'s '
      'how Android works.',
  'Исчезающие в новых чатах': 'Disappearing in new chats',
  'выключены — включите в чате, если нужно': 'off — turn them on in a chat if needed',
  '{timer} — ставится, когда собеседник ответит на ваше приглашение':
      '{timer} — set when someone answers your invite',
  'Маскировочный трафик': 'Cover traffic',
  'Опал иногда шлёт собеседникам пустые сообщения, неотличимые от настоящих: релей не видит, когда и сколько вы переписываетесь. Около 5 КБ в час на контакт':
      'Opal sometimes sends your contacts empty messages that look exactly like real ones, so relays can\'t tell when '
      'or how much you chat. About 5 KB an hour per contact',
  'Таймер ставит тот, кто приглашал, — сразу, как только собеседник ответит. Его видно обоим, и в чате его можно сменить в любой момент.':
      'The timer is set by whoever sent the invite, as soon as the other person answers. Both of you see it, and it '
      'can be changed in the chat at any time.',
  'Мосты от контактов': 'Bridges from contacts',
  'Когда Опал подключён через мост от Tor Project, он раз в несколько дней передаёт его контактам в зашифрованном сообщении, а их мосты пробует сам — после всех остальных. Ваши свои мосты не передаются никогда. Учтите: тот, кто держит мост, видит IP подключившегося.':
      'When Opal is connected through a bridge from the Tor Project, every few days it passes that bridge to your '
      'contacts in an encrypted message, and tries theirs itself — after all the others. Bridges you added yourself '
      'are never passed on. Keep in mind: whoever runs a bridge sees the IP of those who connect to it.',
  'Сейчас от контактов: {n}': 'From contacts now: {n}',
  'Все файлы': 'All files',
  'Файл больше 20 МБ — такой Опал пока не отправит': 'The file is over 20 MB — Opal can’t send files that big yet',
  'Файл для отправки': 'File to send',
  'Сохранить файл': 'Save file',
  'Не удалось сохранить файл': 'Couldn’t save the file',
  'Файл': 'File',
  'Это сообщение уже нельзя изменить': 'This message can no longer be edited',
  'Изменить': 'Edit',
  'Переслать': 'Forward',
  'Без места съёмки и других следов': 'Without location and other traces',
  'Любой, до 20 МБ, как есть': 'Any file up to 20 MB, as is',
  'Переслано: {name}': 'Forwarded to {name}',
  'Вы': 'You',
  'Изменение сообщения': 'Editing message',
  'Ответ: {name}': 'Reply to {name}',
  'Поиск в переписке': 'Search in chat',
  'изменено': 'edited',
  'Вложение': 'Attach',
  'Без звука': 'Mute',
  'Сообщения приходят молча, без уведомлений; счётчик непрочитанных остаётся': 'Messages arrive silently, without notifications; the unread counter stays',
  'Файл сохранён': 'File saved',
  'Файл уйдёт как есть, вместе со всем, что записано внутри: например, автором документа или местом съёмки у фото. Фото без следов лучше отправлять как фото.': 'The file is sent as is, with everything recorded inside it — for example, the document’s author or a photo’s location. To send a photo without traces, send it as a photo.',
  'Ищем по тексту, подписям и именам файлов — только на этом устройстве': 'Searching text, captions and file names — only on this device',
  'Ничего не нашлось': 'Nothing found',
  'бывший участник': 'former member',
  'Создатель группы выключил исчезающие сообщения': 'The group creator turned off disappearing messages',
  'Создатель группы включил исчезающие сообщения: {timer}': 'The group creator turned on disappearing messages: {timer}',
  'Это может только создатель группы': 'Only the group creator can do this',
  'В группе уже 50 участников': 'The group already has 50 members',
  'Исчезающие сообщения в группе включает создатель': 'Only the group creator can set disappearing messages',
  'Новые сообщения сотрутся у всех участников через выбранное время после получения. Участники увидят, что вы сменили таймер.': 'New messages will be erased for every member the chosen time after they arrive. Members will see that you changed the timer.',
  'О группе': 'About the group',
  'Ждём, пока создатель добавит вас в группу': 'Waiting for the creator to add you to the group',
  'Вы больше не в этой группе': 'You are no longer in this group',
  'ждём, пока создатель добавит вас': 'waiting for the creator to add you',
  'вы больше не в группе': 'you are no longer in the group',
  'пока только вы': 'just you so far',
  'вы, {names}': 'you, {names}',
  'Ждём, пока создатель добавит вас': 'Waiting for the creator to add you',
  'Вы больше не в группе': 'You are no longer in the group',
  'Участников: {n}': 'Members: {n}',
  'Новая группа': 'New group',
  'Название группы': 'Group name',
  'Ваше имя в группе': 'Your name in the group',
  'Так вас увидят участники, которых вы не знаете': 'This is how members you don’t know will see you',
  'КОГО ПОЗВАТЬ': 'WHO TO INVITE',
  'Каждый получит приглашение и сам решит, вступать ли. Вы — создатель: только вы зовёте и убираете участников. До 50 человек.': 'Everyone gets an invitation and decides whether to join. You are the creator: only you invite and remove members. Up to 50 people.',
  'Вступить в «{name}»': 'Join “{name}”',
  'Вступить': 'Join',
  '{name} зовёт вас в группу': '{name} invites you to a group',
  'Отказаться': 'Decline',
  'Новое название увидят все участники': 'All members will see the new name',
  'Все ваши контакты уже в группе': 'All your contacts are already in the group',
  'Убрать «{name}» из группы?': 'Remove “{name}” from the group?',
  'Участник больше не увидит новых сообщений. Ключ группы сменится у всех автоматически.': 'They will no longer see new messages. The group key changes for everyone automatically.',
  'Распустить группу?': 'Close the group?',
  'Выйти из группы?': 'Leave the group?',
  'Вы создатель: если выйти, группа закроется у всех участников. Переписка у каждого останется.': 'You are the creator: if you leave, the group closes for all members. Everyone keeps their copy of the chat.',
  'Новые сообщения перестанут приходить. Вернуться можно, только если создатель позовёт снова.': 'New messages will stop arriving. You can come back only if the creator invites you again.',
  'Распустить': 'Close',
  'Выйти': 'Leave',
  'Группа закроется у всех, а переписка исчезнет с этого устройства без возможности восстановления.': 'The group closes for everyone, and the chat is erased from this device for good.',
  'Вы выйдете из группы, а переписка исчезнет с этого устройства без возможности восстановления.': 'You will leave the group, and the chat is erased from this device for good.',
  'Переписка исчезнет с этого устройства без возможности восстановления.': 'The chat is erased from this device for good.',
  'участников: {n}': 'members: {n}',
  'УЧАСТНИКИ': 'MEMBERS',
  '{name} (вы)': '{name} (you)',
  'создатель': 'creator',
  'в контактах: {name}': 'in contacts: {name}',
  'представлен создателем': 'introduced by the creator',
  'Убрать из группы': 'Remove from group',
  'контакт': 'contact',
  'позван, ждём ответа': 'invited, waiting for an answer',
  'Участников, которых нет у вас в контактах, представил создатель группы. Их ключи вы знаете с его слов — если не доверяете ему, не пишите в группе лишнего.': 'Members who are not in your contacts were introduced by the group creator. You know their keys only from the creator — if you don’t trust them, don’t share too much in the group.',
  'Позвать участника': 'Invite a member',
  'Распустить группу': 'Close the group',
  'Выйти из группы': 'Leave the group',
  'Удалить группу и переписку': 'Delete group and chat',
  'Телефон': 'Phone',
  'Компьютер': 'Computer',
  'Это можно только на главном устройстве': 'Only the main device can do this',
  'Устройств уже пять — сначала отвяжите одно': 'You already have five devices — unlink one first',
  'Привязать можно только новый Опал, без контактов и групп': 'Only a fresh Opal with no contacts or groups can be linked',
  'Это устройство ещё подключается к группе — подождите немного': 'This device is still joining the group — wait a little',
  'Собеседник ещё не отозвался на этом устройстве. Если у него старая версия Опала, пишите ему с главного устройства.': 'This contact hasn\'t reached this device yet. If they have an older Opal, write to them from your main device.',
  'ждём, пока собеседник отзовётся': 'waiting for the contact to reach this device',
  'Опал уже есть на телефоне? Привязать': 'Already have Opal on your phone? Link',
  'Устройство привязано': 'Device linked',
  'Контакты и группы придут с главного устройства. Новых людей приглашайте с него.': 'Contacts and groups will arrive from your main device. Invite new people from there.',
  'у собеседника устройств: {n}': 'contact devices: {n}',
  'без имени': 'unnamed',
  'Отвязать «{name}»?': 'Unlink “{name}”?',
  'Устройство перестанет получать сообщения — и ваши, и собеседников. Переписка, которая уже на нём, останется там: если его украли, расколите на нём камень, когда сможете.': 'The device will stop receiving messages — yours and your contacts’. Chats already on it stay there: if it was stolen, split the stone on it when you can.',
  'Отвязать': 'Unlink',
  'Устройства': 'Devices',
  'Это устройство отвязали на главном. Новые сообщения сюда больше не придут. Если оно вам больше не нужно, расколите камень в настройках.': 'This device was unlinked on the main one. New messages will no longer arrive here. If you no longer need it, split the stone in settings.',
  'Главное устройство — «{name}». Приглашать людей, создавать группы и привязывать устройства можно только на нём.': 'Your main device is “{name}”. Only it can invite people, create groups and link devices.',
  'Опал может быть сразу на телефоне и компьютере (до пяти устройств). Это устройство — главное. Переписка, которая была до привязки, на новое устройство не переносится.': 'Opal can live on your phone and computer at once (up to five devices). This device is the main one. Chats from before linking are not copied to a new device.',
  'это устройство': 'this device',
  'главное': 'main',
  'привязано {date}': 'linked {date}',
  'Привязать устройство': 'Link a device',
  'Это новое устройство — привязать к главному': 'This is a new device — link it to the main one',
  'Привязано. Контакты появятся, когда собеседники отзовутся': 'Linked. Contacts will appear as they reach this device',
  'Привязать к главному': 'Link to main device',
  'На главном устройстве откройте «Настройки → Устройства → Привязать устройство» и отсканируйте код или вставьте ссылку. Код действует 10 минут.': 'On your main device open “Settings → Devices → Link a device” and scan the code or paste the link. The code works for 10 minutes.',
  'Кто примет этот код, получит все ваши переписки с этого момента. Не показывайте его никому, кроме своего главного устройства.': 'Whoever accepts this code gets all your chats from now on. Show it to nothing but your own main device.',
  'Ждём главное устройство…': 'Waiting for the main device…',
  'Это не код привязки. Его показывает новое устройство в «Устройствах»': 'This is not a link code. The new device shows it under “Devices”',
  'Вставьте ссылку с нового устройства': 'Paste the link from the new device',
  'Как назвать устройство? Например, «Ноутбук»': 'What should the device be called? For example, “Laptop”',
  '«{name}» привязано. Контакты и группы переедут туда сами': '“{name}” is linked. Contacts and groups will move there by themselves',
  'На новом устройстве откройте «Настройки → Устройства» и нажмите «Это новое устройство». Появится код — отсканируйте его или вставьте ссылку.': 'On the new device open “Settings → Devices” and tap “This is a new device”. A code appears — scan it or paste the link.',
  'Название, например «Ноутбук»': 'Name, for example “Laptop”',
  'Привязать': 'Link',
  'УСТРОЙСТВА': 'DEVICES',
  'Мои устройства': 'My devices',
  'это устройство отвязано': 'this device is unlinked',
  'устройств: {n}': 'devices: {n}',
  'Опал сразу на телефоне и компьютере': 'Opal on your phone and computer at once',
  'Файл исчезнет у всех участников': 'The file will disappear for all members',
  'Сообщение исчезнет у участников, когда их Опал будет в сети': 'The message will disappear for members when their Opal is online',
  'Закрепить можно не больше пяти чатов': 'You can pin up to five chats',
  'Черновик: ': 'Draft: ',
  'Открепить': 'Unpin',
  'Закрепить наверху': 'Pin to top',
  'Голосовое сообщение': 'Voice message',
  'Не удалось открыть голосовое': 'Could not open the voice message',
  'Нет разрешения на микрофон': 'No microphone permission',
  'Микрофон недоступен': 'Microphone unavailable',
  'Голосовое слишком короткое': 'Voice message is too short',
  'Записать голосовое': 'Record a voice message',
  'Отменить запись': 'Cancel recording',
  'осталось {time}': '{time} left',
};
