### Русский перевод RowJoin.
### Формат — Fluent: https://projectfluent.org/fluent/guide/
### Как добавить свой язык — в README, раздел «Языки».

# Самоназвание языка: так он подписан в настройках.
language-name = Русский

## Языки и переводы

lang-problem-file-name = { $file }: имя файла должно быть кодом языка, например de.ftl или pt-BR.ftl
lang-problem-read = { $file }: не удалось прочитать: { $error }
lang-problem-syntax = { $file }, строка { $line }: { $error }
lang-problem-duplicate = { $file }: этот язык уже задан в { $first }, файл пропущен
lang-problem-no-name = { $file }: нет строки language-name, язык подписан кодом
lang-problems-note =
    Файлы переводов: { $n ->
        [one] { $n } замечание
        [few] { $n } замечания
       *[many] { $n } замечаний
    } — подробности в настройках
lang-reloaded = Список языков обновлён
lang-dir-open-failed = Не удалось открыть папку переводов: { $error }
settings-section-language = Язык и переводы
settings-language = Язык (Language)
settings-language-auto = Как в системе — { $language }
settings-language-missing = { $code } (нет файла)
settings-language-coverage = { $language } — переведено { $percent }%
settings-translations = Переводы
settings-translations-folder = Папка переводов
settings-translations-folder-tip =
    Файл <код языка>.ftl отсюда появляется в списке языков, например de.ftl
    { $dir }
settings-translations-reload = Перечитать
settings-translations-reload-tip = Прочитать файлы переводов заново — после правки или добавления

## Темы оформления

theme-problems-note =
    Файлы тем: { $n ->
        [one] { $n } замечание
        [few] { $n } замечания
       *[many] { $n } замечаний
    } — подробности в окне «Тема»
theme-reloaded = Список тем обновлён
theme-dir-open-failed = Не удалось открыть папку тем: { $error }
theme-copied = Создана тема «{ $name }»: { $path } — поменяйте в ней цвета и нажмите «Перечитать»
theme-copy-failed = Не удалось создать файл темы: { $error }
theme-file-need-section = нужна секция [{ $key }]
theme-file-unknown-key = неизвестный ключ
theme-file-no-name = не указано имя темы: добавьте строку name = "…"
theme-file-need-string = нужна строка в кавычках
theme-file-need-color = нужен цвет вида "#rrggbb" или "#rrggbbaa", а здесь { $value }
theme-file-need-colors = нужен список из 7 цветов вида "#rrggbb"
theme-file-duplicate = { $file }: тема «{ $name }» уже есть в { $first }, этот файл пропущен
theme-file-no-base = { $file }: extends — темы «{ $base }» нет, недостающие цвета взяты из стандартной
theme-copy-name = { $label } (копия)
theme-copy-name-n = { $label } (копия { $n })
theme-file-header = # Тема RowJoin. Формат файла описан в README, раздел «Темы».
theme-file-header-hint = # Поменяйте цвета, сохраните файл и нажмите «Перечитать» в окне «Тема».
theme-window-title = Тема
theme-palette = Палитра
theme-missing = { $name } (нет файла)
theme-variant = Вариант
theme-light = Светлая
theme-dark = Тёмная
theme-custom = Свои темы
theme-folder = Папка тем
theme-folder-tip =
    Файлы *.toml отсюда появляются в списке палитр
    { $dir }
theme-reload = Перечитать
theme-reload-tip = Прочитать файлы тем заново — после правки или добавления
theme-copy = Копия текущей
theme-copy-tip = Записать текущую тему в папку тем — заготовка для своей
theme-problems = Замечания к файлам тем
theme-standard = Стандартная

## Общее

error-no-config-dir = не найден каталог настроек
button-done = Готово
button-reset = Сбросить
button-close = Закрыть
window-close = Закрыть (Esc)
rows-count = { $n } { $n ->
        [one] строка
        [few] строки
       *[many] строк
    }
button-cancel = Отмена
button-save = Сохранить
file-filter-all = Все файлы
loading = Загрузка…
nothing-found = Ничего не найдено
action-new-connection = Новое подключение…
action-new-console = Новая SQL-консоль
action-refresh = Обновить
action-disconnect = Отключиться
action-open-table-data = Открыть данные таблицы
action-stop = Остановить
action-rename = Переименовать…
button-close-others = Закрыть остальные
file-open-failed = Не удалось открыть файл: { $error }
action-open-sqlite = Открыть файл SQLite…
action-copy = Копировать
action-delete = Удалить
action-rename-button = Переименовать
preview-section = Предпросмотр
no-connection = Нет подключения
error-empty-response = пустой ответ
settings-save-failed = Не удалось сохранить настройки: { $error }

## Подключения

conn-ssl-disable = Выключен
conn-ssl-prefer = Если доступен
conn-ssl-require = Обязателен
conn-color-none = Без цвета
conn-color-red = Красный (прод)
conn-color-orange = Оранжевый
conn-color-yellow = Жёлтый
conn-color-green = Зелёный (тест)
conn-color-blue = Синий
conn-color-violet = Фиолетовый
conn-need-sqlite-file = Укажите файл базы SQLite
conn-need-host = Укажите хост
conn-need-user = Укажите пользователя
conn-dialog-new = Новое подключение
conn-dialog-edit = Настройки подключения
conn-copy-name = { $name } (копия)
conn-copy-name-n = { $name } (копия { $n })
conn-field-driver = Тип БД
conn-field-name = Название
conn-field-name-hint = подставится автоматически
conn-field-color = Цвет
conn-field-file = Файл
conn-field-file-hint = путь к .db / .sqlite
conn-browse = Обзор…
conn-file-created = Если файла нет, он будет создан
conn-field-host = Хост
conn-field-port = Порт
conn-field-database = База данных
conn-optional = необязательно
conn-field-user = Пользователь
conn-field-password = Пароль
conn-field-folder = Папка
conn-field-folder-hint = без папки
conn-field-folder-pick = Выбрать существующую папку
conn-field-url-tip = Строка подключения: вставьте URL (postgresql://, mysql://, mariadb://, sqlite:, jdbc:…), и поля заполнятся. Пароль здесь не показывается.
conn-url-bad = Не удаётся разобрать строку подключения
conn-url-scheme = Неизвестный тип строки подключения: { $scheme }
conn-testing = Проверяю подключение…
conn-test-ok = Успешно: { $version }
conn-test = Проверить подключение
conn-closed = Подключение закрыто
conn-connected = { $name }: подключено

## Автодополнение

completion-table = таблица
completion-function = функция
completion-type = тип
completion-schema = схема
completion-loading = Загрузка метаданных…
completion-connect = Подключитесь, чтобы видеть таблицы

## Редактор SQL: неизвестные имена, сведения об объекте, раскрытие *, оформление

diag-unknown-schema = Нет такой схемы: { $name }
diag-unknown-table = Нет такой таблицы: { $name }
diag-unknown-column = В таблице { $table } нет колонки { $column }
doc-table = Таблица
doc-view = Представление
doc-column-of = Колонка таблицы
doc-more = …и ещё { $n }
goto-nothing = Под курсором нет таблицы или колонки
star-not-here = Alt+Enter раскрывает * — поставьте курсор на * в списке SELECT
star-no-tables = В запросе нет таблиц, чтобы раскрыть *
star-subquery = { $name } — подзапрос или CTE: его колонки неизвестны
star-unknown-table = Нет такой таблицы: { $name }
format-failed = Не удалось оформить: запрос не распознан

## Параметры запроса и запись без WHERE

params-title = Параметры запроса
params-hint = Значения вставляются в запрос как есть: строки — в кавычках, например 'abc'.
params-run = Выполнить
unsafe-title = Изменить все строки?
unsafe-delete = DELETE без WHERE удалит все строки таблицы { $table }.
unsafe-update = UPDATE без WHERE изменит все строки таблицы { $table }.
unsafe-hint = Добавьте WHERE, чтобы изменить только нужные строки.
unsafe-run = Всё равно выполнить

## История запросов

history-title = История запросов
history-search = Поиск
history-all-conns = Все подключения
history-empty = Запросов ещё не выполняли
history-none-found = Ничего не найдено
history-insert = Вставить в консоль
history-clear = Очистить историю
history-clear-confirm = Нажмите ещё раз, чтобы очистить
history-copied = Запрос скопирован

## Переход к таблице

goto-title = Перейти к таблице
goto-hint = Enter — данные, Shift+Enter — структура
goto-search = Имя таблицы
goto-no-connections = Подключитесь к базе — здесь появятся её таблицы
goto-none-found = Такой таблицы нет

## База данных

db-ddl-not-found = DDL для { $table } не найден
db-index-expression = (выражение)
db-sequence-unused = ещё не использовалась
db-source-no-access = Нет доступа к тексту { $name }
db-source-unsupported = Эта СУБД не показывает текст объекта
db-mysql-temp-shadow = Не удалось подтвердить постоянную таблицу { $target }. Проверьте, не перекрыта ли она временной таблицей.
db-mysql-engine-no-rollback = Движок { $engine } таблицы { $target } не гарантирует откат изменений
db-mysql-engine-unknown = Не удалось однозначно определить движок таблицы { $target }
db-edit-session-encoding = Сеанс работает не в UTF-8 ({ $encoding }): текст из правки записался бы искажённым, а сетка этого не показала бы. Выполните { $fix } и сохраните снова.
db-ddl-not-received = DDL не получен
db-mysql-no-database = Не выбрана база данных — укажите схему в запросе (база.таблица)
db-not-countable = Посчитать строки можно только для SELECT-запросов
db-pg-detail = Подробности: { $detail }
db-pg-hint = Подсказка: { $hint }
db-pg-position = Позиция: { $position }
db-object-not-found = { $name } не найдена
db-pg-table-not-in-search-path = Таблица { $table } не найдена в search_path
db-kind-table = таблица
db-kind-view = представление
db-kind-matview = мат. представление
db-kind-foreign = внешняя таблица
db-kind-system = системная
db-replay-forbidden = Этот запрос нельзя повторять при просмотре результата
db-replay-schema-changed = Схема источника изменилась или неизвестна. Выполните исходный запрос заново в консоли.
db-statement-failed =
    Запрос { $index } из { $total }:
    { $error }
db-tx-state-failed = Не удалось проверить состояние транзакции: { $error }
db-edits-rolled-back = Пакет изменений отменён.
db-edits-rollback-failed = Не удалось отменить пакет: { $error }. Проверьте данные перед повтором.
db-edits-tx-lost = Вернуться к точке сохранения не удалось: { $error }. Похоже, сервер откатил всю транзакцию — изменения, сделанные в ней до сохранения, тоже пропали. Проверьте данные, прежде чем продолжать.
db-tx-begin-failed = Не удалось начать транзакцию: { $error }
db-edit-row-not-found = строка не найдена с исходными значениями: данные изменили или удалили — другой сеанс, триггер или внешний ключ (каскад, SET NULL) после предыдущих запросов пакета. Сверьте изменения со свежими данными или сохраните связанные строки по отдельности
db-edit-row-not-unique = запрос задел бы { $n } { $n ->
        [one] строку
        [few] строки
       *[many] строк
    } вместо одной — ключ не уникален
db-edit-rows-unknown = сервер не сообщил, сколько строк изменено
db-edit-insert-skipped = сервер не вставил строку: её отменил триггер или правило (RULE)
db-edit-server-warnings = сервер записал бы не то, что введено, и прислал предупреждение (так бывает, когда в sql_mode нет STRICT_TRANS_TABLES): { $warnings }
db-commit-unconfirmed = Нет подтверждения завершения записи: { $error }. Проверьте данные перед повтором.
db-rollback-error = Ошибка отката: { $error }
db-edits-in-open-tx = Изменения внесены в открытую транзакцию и ещё не зафиксированы: нажмите «Зафиксировать» (COMMIT) или «Откатить» (ROLLBACK).
bytes-count = { $n } { $n ->
        [one] байт
        [few] байта
       *[many] байт
    }
db-edit-statement-problem =
    Запрос { $index } из { $total }: { $problem }.
    { $sql }
db-edit-bad-statement =
    Внутренняя ошибка: ожидался UPDATE или DELETE с WHERE или INSERT одной строки, получено:
    { $sql }
db-edit-bad-fetch =
    Внутренняя ошибка: ожидался SELECT, получено:
    { $sql }

## Результаты запросов

result-summary-limited-total = Показано { $n } из { $total } { $total ->
        [one] строки
       *[other] строк
    } (лимит) · { $time }
result-summary-limited = Показаны первые { $n } { $n ->
        [one] строка
        [few] строки
       *[many] строк
    } — есть ещё (лимит консоли) · { $time }
result-summary-rows = { $n } { $n ->
        [one] строка
        [few] строки
       *[many] строк
    } · { $time }
result-summary-affected = Затронуто строк: { $n } · { $time }
result-summary-done = Выполнено · { $time }
duration-ms = { $ms } мс
duration-s-ms = { $s } с { $ms } мс

## Правка данных

value-kind-int = целое число
value-kind-decimal = число
value-kind-bool = логическое
value-kind-date = дата
value-kind-time = время
value-kind-datetime = дата и время
value-kind-enum = перечисление
value-kind-text = текст
value-kind-binary = двоичные данные
value-hint-int = целое число
value-hint-decimal = число, например 109.00
value-hint-date = ГГГГ-ММ-ДД
value-hint-time = ЧЧ:ММ:СС
value-hint-datetime = ГГГГ-ММ-ДД ЧЧ:ММ:СС
edit-required = Значение обязательно: колонка NOT NULL
edit-binary-readonly = Двоичные данные здесь не редактируются
edit-computed-readonly = Значение { $column } вычисляет сервер (GENERATED) — вручную его не задать
edit-need-int = Нужно целое число
edit-need-decimal = Нужно число, например 109.00
edit-ambiguous-comma = Неоднозначно: «{ $value }» — это { $fraction } или { $thousands }? Введите число с точкой или без разделителя
edit-need-bool = Нужно true или false
edit-need-date = Дата в формате ГГГГ-ММ-ДД
edit-need-time = Время в формате ЧЧ:ММ:СС
edit-need-datetime = Дата и время в формате ГГГГ-ММ-ДД ЧЧ:ММ:СС
edit-bad-json = Некорректный JSON: { $error }
edit-need-uuid = Нужен UUID: 32 шестнадцатеричные цифры
edit-allowed-values = Допустимые значения: { $values }
edit-table-not-found = Таблица { $table } не найдена
edit-columns-mismatch = Не удалось сопоставить колонки результата ({ $result }) с колонками таблицы { $table } ({ $expected }) — изменять результат нельзя
edit-no-primary-key = У таблицы { $table } нет первичного ключа и показанных колонок, по которым можно найти строку
edit-view-no-key = { $table } — представление без первичного ключа: строки нельзя однозначно найти
edit-key-column-missing = В результате нет колонки первичного ключа «{ $column }» (взятой как есть, без выражений)
edit-binary-key = Ключ содержит двоичное значение: в результате доступно только его текстовое представление
edit-not-single-table = результат не из одной таблицы
edit-not-single-table-detail = результат не из одной таблицы (соединение, группировка, подзапрос или UNION)
edit-columns-read-failed = не удалось прочитать колонки { $table }: { $error }
edit-schema-unknown = не удалось определить схему на момент чтения
edit-no-connection = нет подключения

## Экспорт

export-delim-comma = Запятая  ,
export-delim-semicolon = Точка с запятой  ;
export-delim-tab = Табуляция
export-delim-pipe = Вертикальная черта  |
export-need-table = Укажите таблицу для запросов
export-need-key = Отметьте колонки ключа: по ним UPDATE найдёт строку (WHERE)
export-all-key = Все колонки отмечены как ключ — обновлять нечего
export-xlsx-no-preview = Excel — двоичный формат, текстом его не показать
export-sheet-query = Запрос
export-sheet-result = Результат
export-xlsx-too-big = На лист Excel помещается не больше { $max_rows } строк и { $max_cols } колонок, а нужно { $rows } × { $cols }
export-xlsx-write-failed = Не удалось записать Excel: { $error }
export-mkdir-failed = Не удалось создать папку { $dir }: { $error }
export-write-failed = Не удалось записать файл: { $error }
export-scope-loaded = Загруженные — { $rows }
export-scope-all-loaded = Все строки — { $rows }
export-preview-first = Предпросмотр (первые { $rows }):
export-need-file = Укажите файл
export-title = Экспорт данных
export-copy-clipboard = Копировать в буфер
export-xlsx-binary = Excel — двоичный формат
export-to-file = Экспорт в файл
export-format = Формат:
export-json-note = Массив объектов: числа и логические значения — без кавычек, JSON-колонки — вложенными, NULL — null
export-header = Заголовок колонок
export-transpose = Транспонировать (колонки — строками)
export-delimiter = Разделитель:
export-null-as = NULL как:
export-null-hint = пустая строка
export-query-sheet = Запрос на отдельном листе
export-xlsx-note = Числа и даты записываются значениями Excel, NULL — пустой ячейкой
export-table = Таблица:
export-multirow = Несколько строк в одном INSERT, по
export-update-key = Ключ для WHERE (по нему ищется строка):
export-update-set = Остальные колонки попадут в SET
export-rows = Строки:
export-all-rows-tip = Запрос выполнится ещё раз, без лимита строк
export-all-query-rows = Все строки запроса
export-local-filters = Учитываются локальные фильтры и сортировка таблицы
export-unsaved-edits = Несохранённые изменения в выгрузку не попадут
export-file = Файл:
export-pick-file = Выбрать файл…
export-file-exists = Файл уже есть и будет перезаписан
export-open-after = Открыть файл после экспорта
export-nothing = Нечего экспортировать: нет строк результата
export-all-query-rows-n = Все строки запроса — { $n }
export-not-replayable = Запрос нельзя безопасно выполнить ещё раз — выгрузятся только загруженные строки
export-all-table-rows-n = Все строки таблицы — { $n }
export-all-table-rows = Все строки таблицы
export-with-where = (с фильтром WHERE)
export-failed = Экспорт не выполнен: { $reason }
export-failed-closed = Экспорт не выполнен: результат уже закрыт
export-loading-all = Экспорт: загружаю все строки…
export-failed-no-connection = Экспорт не выполнен: нет подключения к базе
export-failed-empty = Экспорт не выполнен: пустой ответ
export-failed-columns-changed = Экспорт не выполнен: колонки результата изменились — откройте экспорт заново
export-copied = Скопировано в буфер обмена: { $rows }
export-writing = Экспорт: записываю { $rows } в { $path }…
export-done = Экспорт завершён: { $rows } → { $path }
toast-close = Закрыть
toast-open-file = Открыть
toast-show-in-folder = Показать в папке
toast-copy = Копировать
toast-copied = Текст уведомления скопирован

## Импорт

import-title = Импорт данных
import-menu = Импорт данных…
import-tip = Импорт данных из файла… (CSV, Excel, JSON)
import-file-filter = Данные
import-file = Файл:
import-pick-file = Выбрать файл…
import-format = Формат:
import-delimiter = Разделитель:
import-encoding = Кодировка:
import-sheet = Лист:
import-header = Первая строка — имена колонок
import-null-as = NULL как:
import-null-hint = только пустое поле
import-csv-note = Пустое поле — NULL, а в обязательной текстовой колонке — пустая строка. "" в кавычках — всегда пустая строка.
import-excel-note = Числа и даты берутся значениями Excel, пустая ячейка — NULL.
import-json-note = Массив объектов или по объекту на строке (JSON Lines): ключи — имена колонок, null — NULL.
import-clear = Удалить все строки таблицы перед импортом
import-clear-warning = Все строки «{ $table }» будут удалены — в той же транзакции, что и импорт
import-mapping = Колонки таблицы и чем их заполнить:
import-skip = — не заполнять
import-read-only-col = только чтение
import-preview-first = Первые строки ({ $rows }) — так они будут записаны
import-rows = Строк данных: { $n }
import-reading = Чтение файла…
import-loading-columns = Загрузка колонок таблицы…
import-columns-failed = Не удалось получить колонки таблицы: { $error }
import-no-columns = таблица не найдена или в ней нет колонок
import-read-failed = Не удалось прочитать файл: { $error }
import-need-file = Выберите файл
import-file-missing = Файл не найден
import-no-rows = В файле нет строк данных
import-nothing-mapped = Выберите колонки файла для колонок таблицы
import-required-unmapped = Колонка «{ $column }» обязательна (NOT NULL без значения по умолчанию): выберите для неё колонку файла
import-ragged = В строках разное число полей ({ $min }–{ $max }) — проверьте разделитель
import-counter-mapped = «{ $column }» — счётчик, но значения возьмутся из файла
import-start = Импортировать
import-start-clear = Удалить строки и импортировать
import-stop = Остановить
import-checking = Проверка данных: { $done } из { $total }
import-writing = Запись в БД: { $done } из { $total }
import-committing = Фиксация транзакции…
import-done = Импортировано { $rows } в «{ $table }»
import-done-cleared = Импортировано { $rows } в «{ $table }», прежних строк удалено: { $deleted }
import-failed = Импорт не выполнен
import-stopped = Импорт остановлен
import-rolled-back = Транзакция отменена: в таблице ничего не изменилось.
import-read-only = Подключение только для чтения — импорт недоступен
import-not-connected = Нет подключения к базе
import-at-line = Строка { $n }
import-at-record = Запись { $n }
import-at-lines = Строки { $from }–{ $to }
import-at-records = Записи { $from }–{ $to }
import-bad-value = { $at }, колонка «{ $column }»: { $error }
import-rows-problem = { $at }: { $problem }
import-server-rows = сервер вставил { $got } из { $want }
import-statement-failed = Не удалось выполнить запрос: { $error }
import-clear-failed = Не удалось удалить строки таблицы: { $error }
import-unclosed-quote = незакрытая кавычка в строке { $line }
import-not-utf8 = файл не в UTF-8 (строка { $line }) — выберите другую кодировку
import-bad-encoding = файл не читается как { $encoding } — выберите другую кодировку
import-json-error = ошибка JSON в строке { $line }: { $error }
import-json-not-object = { $at }: ожидался объект или массив
import-sheet-missing = лист «{ $sheet }» не найден
import-no-sheets = в книге нет листов
import-column-n = Колонка { $n }

## Таблица результатов

grid-not-table-column = «{ $column }» — не колонка таблицы { $table }, её нельзя изменить
grid-empty-value = <пусто>
grid-nothing-to-undo = Нечего отменять
grid-readonly = Только чтение: { $reason }
grid-saving-wait = Изменения записываются в БД — менять таблицу можно после записи
grid-row-marked-deleted = Строка помечена на удаление — чтобы изменить её, сначала снимите отметку (Delete)
grid-select-rows-to-clone = Выделите строки, которые нужно клонировать
grid-select-rows-to-delete = Выделите строки, которые нужно удалить
grid-new-generated = <generated>
grid-new-default = <default>
calendar-month-of = { $m ->
        [1] января
        [2] февраля
        [3] марта
        [4] апреля
        [5] мая
        [6] июня
        [7] июля
        [8] августа
        [9] сентября
        [10] октября
        [11] ноября
       *[12] декабря
    }
grid-filter-title = Локальный фильтр: { $column }
grid-filter-search = поиск значения
grid-filter-value = Значение
grid-filter-count = Количество
grid-filter-nothing = Ничего не найдено
grid-filter-hint = Отмеченные значения остаются, ничего не отмечено — показаны все строки
grid-menu-filter = Фильтр по значениям…
grid-menu-reset-filter = Сбросить фильтр колонки
grid-menu-reset-filters = Сбросить все фильтры
grid-menu-sort-asc = Сортировать по возрастанию
grid-menu-sort-desc = Сортировать по убыванию
grid-menu-select-column = Выделить колонку
grid-menu-copy-column-name = Копировать имя колонки
grid-computed-column = Вычисляемая колонка — только чтение
grid-header-tip = Клик — сортировка (Shift+клик — добавить колонку), перетаскивание — переставить, воронка — фильтр по значениям
grid-goto-column-tip = Перейти к колонке по имени (Ctrl+G)
grid-find-tip = Найти в результатах (Ctrl+F)
grid-goto-column-hint = имя колонки
grid-menu-edit-cells = Изменить { $n } { $n ->
        [one] ячейку
        [few] ячейки
       *[many] ячеек
    }…
grid-menu-edit = Изменить…
grid-menu-set-null = Установить NULL
grid-menu-revert = Отменить изменения в выделенных ячейках
grid-menu-delete-row = Удалить строку
grid-menu-delete-rows = Удалить { $n } { $n ->
        [one] строку
        [few] строки
       *[many] строк
    }
grid-menu-restore-row = Не удалять строку
grid-menu-restore-rows = Не удалять { $n } { $n ->
        [one] строку
        [few] строки
       *[many] строк
    }
grid-menu-add-row = Добавить строку
grid-menu-clone-row = Клонировать строку
grid-menu-clone-rows = Клонировать { $n } { $n ->
        [one] строку
        [few] строки
       *[many] строк
    }
grid-menu-copy-values = Копировать значения ({ $n })
grid-menu-copy-value = Копировать значение
grid-menu-copy-row = Копировать строку (TSV)
grid-menu-copy-rows = Копировать { $n } { $n ->
        [one] строку
        [few] строки
       *[many] строк
    } (TSV)
grid-menu-copy-all = Копировать всё с заголовками (TSV)
grid-menu-export = Экспорт данных…
grid-menu-filter-by = Показать только { $value }
grid-menu-find-in-db = Найти { $value } в базе…
grid-menu-find-in-db-tip = Искать это значение во всех таблицах подключения
grid-menu-show-value = Показать значение…
grid-value-not-saved = Значение не сохранено: { $error }
grid-mass-edit-badge = В { $n } { $n ->
        [one] ячейку
        [few] ячейки
       *[many] ячеек
    }
grid-agg-count = Кол-во: { $n }
grid-agg-sum = Сумма: { $value }
grid-agg-avg = Ср.: { $value }
grid-agg-min = Мин.: { $value }
grid-agg-max = Макс.: { $value }
grid-agg-nulls = NULL: { $n }
grid-copied-as = Скопировано как { $format }: { $rows }
grid-fk-none = У колонки «{ $column }» нет внешнего ключа
grid-fk-null = В колонке ключа NULL — строка ни на что не ссылается
grid-menu-copy-as = Копировать как
grid-menu-paste = Вставить
grid-menu-edit-value = Изменить в окне…
grid-menu-goto-ref = Перейти к { $table }
grid-menu-referencing = Ссылающиеся строки
grid-menu-table-view = Вид таблицы
grid-menu-record-view = Вид записи
grid-menu-hide-column = Скрыть колонку
grid-menu-hidden-columns = Скрытые колонки ({ $n })
grid-menu-show-all-columns = Показать все
grid-table-view-tip = Вид таблицы: записи — строками
grid-record-view-tip = Вид записи: поля — сверху вниз, записи — колонками
grid-paste-select = Выделите ячейку, куда вставить
grid-paste-empty = В буфере обмена пусто
grid-paste-too-wide = Данные шире таблицы: справа от выделенной ячейки { $n ->
        [one] помещается { $n } колонка
        [few] помещаются { $n } колонки
       *[many] помещаются { $n } колонок
    }
grid-paste-bad-value = Строка { $row }, колонка «{ $column }»: { $error }
grid-paste-readonly = Все колонки, куда пришлись значения, — только для чтения
grid-paste-not-here = Вставлять можно в таблицу, которую можно править
grid-pasted = Вставлено значений: { $n }
grid-pasted-rows = добавлено строк: { $n }
grid-pasted-skipped = пропущено (только чтение): { $n }
grid-value-stale = Данные таблицы обновились — откройте значение заново
grid-value-readonly = Эту ячейку нельзя изменить
grid-value-not-null = Колонка «{ $column }» не допускает NULL
grid-value-set = Значение изменено — в БД оно уйдёт вместе с остальными правками
value-apply = Применить
value-wrap = Переносить строки
value-json-pretty = Форматировать JSON
value-json-compact = В одну строку
value-not-json = Это не JSON — отформатировать не получилось
value-readonly = только просмотр
value-stats = { $chars } симв. · { $lines } стр.

## Поиск и замена (Ctrl+F, Ctrl+H) в скрипте и в таблице

find-hint = найти
find-replace-hint = заменить на
find-case = Учитывать регистр (Alt+C)
find-word = Только слово целиком (Alt+W)
find-regex = Регулярное выражение (Alt+R)
find-prev = Предыдущее совпадение (Shift+F3)
find-next = Следующее совпадение (F3)
find-close = Закрыть поиск (Esc)
find-toggle-replace = Заменить (Ctrl+H)
find-only-rows = Показывать только строки с совпадениями
find-replace = Заменить
find-replace-all = Заменить все
find-replace-tip = Заменить текущее совпадение и перейти к следующему (Enter в поле замены)
find-replace-all-tip = Заменить все совпадения в скрипте (Ctrl+Alt+Enter)
find-bad-regex = Ошибка в выражении
find-none = Нет совпадений
find-count = { $current } из { $total }
find-total = { $total } { $n ->
        [one] совпадение
        [few] совпадения
       *[many] совпадений
    }
find-replaced = Заменено: { $n }

## Запись правок

edit-preview-statements = { $n } { $n ->
        [one] запрос
        [few] запроса
       *[many] запросов
    } в одной транзакции. Запись проверит ключ и исходные значения изменяемых полей.
edits-saved = Изменения записаны в БД
edits-saved-rows = Изменения записаны в БД: { $rows }
edits-saved-rows-note = Записано: { $rows }. { $note }
edits-deleted-rows = удалено { $rows }
edits-updated-deleted-rows = изменено { $updated }, удалено { $deleted }
edits-updated-rows = изменено { $rows }
edits-added-rows = добавлено { $rows }
edits-added-unread = Не удалось перечитать { $n } { $n ->
        [one] добавленную строку
        [few] добавленные строки
       *[many] добавленных строк
    }: значения, которые назначил сервер (ключ, значения по умолчанию), в таблице не показаны — обновите данные.
edits-save-error = Не удалось записать изменения:
edits-save-error-short = Не удалось записать изменения: { $error }
edits-session-changed = Данные получены в другом сеансе: обновите данные перед записью
edits-no-originals = Не найдены исходные значения для проверки изменений. Обновите данные таблицы.
edits-none = Нет несохранённых изменений
edits-no-connection = Нет подключения — изменения не записаны
edits-target-loading = Изменения не записаны: ещё проверяется, можно ли править таблицу. Повторите через секунду
edits-target-failed = Изменения не записаны: { $reason }
edits-target-gone = Изменения не записаны: результат уже закрыт или заменён

## Вкладки и панели

tabs-edits-tip = Изменено { $n } { $n ->
        [one] ячейка
        [few] ячейки
       *[many] ячеек
    } в { $rows } { $rows ->
        [one] строке
       *[other] строках
    }.
    Ctrl+Enter — записать в БД, Ctrl+Z — отменить последнее изменение.
tabs-rows-filtered = { $shown } из { $rows }
pager-all-rows = Все строки
tabs-result-unsaved = Есть несохранённые изменения: при новом запуске запроса вкладка останется, пока их не примените или не отмените
tabs-result-pinned = Закреплено: следующий запрос откроет новую вкладку
tabs-result-unpinned = Следующий запрос заменит эту вкладку — закрепите, чтобы оставить
tabs-unsaved = Есть несохранённые изменения: примените (Ctrl+Enter) или отмените их
tabs-revert-all = Отменить все несохранённые изменения
tabs-preview-edits = Предпросмотр изменений: SQL, который будет выполнен
tabs-apply-prod = Применить изменения (Ctrl+Enter). Боевая база: сначала откроется предпросмотр, записать можно только из него.
tabs-apply = Применить изменения в БД (Ctrl+Enter)
tabs-saving = Запись…
tabs-changed = Изменено: { $n }
tabs-deleting = Удалить: { $n }
tabs-deleting-tip = { $n } { $n ->
        [one] строка помечена
        [few] строки помечены
       *[many] строк помечено
    } на удаление. Из базы они удалятся при записи изменений — перед ней откроется предпросмотр запросов. Снять отметку: Delete или Ctrl+Z.
tabs-adding = Добавить: { $n }
tabs-adding-tip = { $n } { $n ->
        [one] новая строка
        [few] новые строки
       *[many] новых строк
    } — в базе их ещё нет. Добавятся при записи изменений; убрать: Delete или Ctrl+Z.
tabs-add-row = Добавить строку
tabs-clone-rows = Клонировать выделенные строки
tabs-clone-rows-select = Клонировать строки: сначала выделите их
tabs-delete-rows = Удалить выделенные строки или снять отметку
tabs-delete-rows-select = Удалить строки: сначала выделите их
tabs-readonly = Только чтение
tabs-keyless = Без первичного ключа
tabs-keyless-tip = У таблицы нет первичного ключа: UPDATE и DELETE ищут строку по значениям всех колонок. Если таких строк несколько (полные дубли), ничего не запишется.
tabs-reset-filters = Сбросить локальные фильтры
tabs-checking-editable = Проверяю, можно ли изменять результат…
pager-blocked = Пагинация недоступна: повторное выполнение запроса может изменить данные
pager-first = В начало
pager-prev = Предыдущая страница
pager-next = Следующая страница
pager-last = В конец
pager-page-size = Сколько строк показывать
pager-of = из { $total }
pager-of-more = из { $total }+
pager-count = Посчитать все строки
tabs-rename-tip = Двойной клик — переименовать
tabs-new-console-tip = Новая SQL-консоль (Ctrl+])
pager-session-changed = Данные получены в другом сеансе: повторите исходный запрос
pager-not-replayable-page = Этот запрос нельзя безопасно повторить для загрузки страницы
pager-not-replayable-count = Этот запрос нельзя безопасно повторить для подсчёта строк

## Обозреватель баз данных

nav-title = Базы данных
nav-collapse-all = Свернуть всё
nav-connection-properties = Свойства подключения…
nav-ddl-tip = DDL выбранной таблицы
nav-filter-hint = Фильтр таблиц
nav-no-connections = Подключений пока нет
nav-create-connection = Создать подключение
nav-drop-sqlite = или перетащите файл SQLite в окно
nav-not-connected = Не подключено
nav-connect = Подключиться
nav-menu-color = Цвет
nav-menu-properties = Свойства…
nav-menu-duplicate = Дублировать…
nav-menu-delete = Удалить…
nav-connecting = Подключение…
nav-no-tables = Нет таблиц
nav-open-data = Открыть данные
nav-structure = Структура
nav-copy-name = Копировать имя
nav-paste-url = или вставьте строку подключения (Ctrl+V)
nav-find-value = Найти значение в базе…
nav-find-value-schema = Найти значение в схеме…
nav-find-value-tip = Найти значение во всех таблицах подключения
nav-menu-folder = Переместить в папку
nav-menu-schemas = Показывать схемы
nav-folder-none = Без папки
nav-folder-ungroup = Убрать папку
nav-folder-ungroup-tip = Подключения останутся, они просто выйдут из папки
menu-new = Создать
nav-new-tip = Создать: подключение, папку…
new-menu-connection = Подключение
new-menu-connection-in = Подключение в «{ $folder }»
new-menu-url = Подключение по строке (URL)…
new-menu-folder = Папка…
nav-folder-new-item = Новая папка…
folder-menu-new-connection = Новое подключение
folder-menu-rename = Переименовать…
folder-empty = Пусто — перетащите сюда подключение
folder-new-title = Новая папка
folder-rename-title = Переименовать папку
folder-name = Имя папки
folder-need-name = Введите имя папки
folder-exists = Папка «{ $name }» уже есть
folder-new-moves = Подключение «{ $name }» переместится в эту папку
url-prompt-title = Подключение по строке
url-prompt-label = Строка подключения
url-prompt-note = postgresql://, mysql://, mariadb://, sqlite:путь, jdbc:… или host=… dbname=… — поля заполнятся, проверите их в следующем окне
prompt-create = Создать
prompt-continue = Далее
nav-schemas-all = Показывать все
nav-schemas-hidden = { $n ->
        [one] Скрыта { $n } схема
        [few] Скрыты { $n } схемы
       *[many] Скрыто { $n } схем
    }
nav-schemas-hidden-tip = Выбрать, какие схемы показывать
nav-group-indexes = Индексы
nav-group-fks = Внешние ключи
nav-group-refs = Ссылаются сюда
nav-group-triggers = Триггеры
nav-group-routines = Функции и процедуры
nav-group-sequences = Последовательности
nav-objects-failed = Не загрузилось: { $error }
nav-procedure = процедура
nav-open-source = Открыть текст
nav-open-table = Открыть { $table }
nav-sql-call = SQL: вызов
nav-sql-nextval = SQL: следующее значение
vsearch-title = Найти значение в базе
vsearch-hint = ID, e-mail, любой текст
vsearch-find = Найти
vsearch-stop = Остановить
vsearch-mode = Сравнение:
vsearch-mode-exact = Точное значение
vsearch-mode-contains = Содержит текст
vsearch-scope = Где:
vsearch-scope-all = Все схемы ({ $n })
vsearch-intro = Просматривает все таблицы: по одному запросу на таблицу, только колонки, где значение может встретиться. На большой базе это долго; поиск можно остановить.
vsearch-listing = Перечисляю таблицы…
vsearch-progress = Таблица { $done } из { $total }: { $table }
vsearch-done = Найдено в { $tables } из { $total } { $total ->
        [one] таблицы
       *[other] таблиц
    }, { $took }
vsearch-none = Не найдено ни в одной из { $total } { $total ->
        [one] таблицы
       *[other] таблиц
    }, { $took }
vsearch-stopped = Остановлено: просмотрено { $done } из { $total }, найдено в { $tables }
vsearch-errors = { $n ->
        [one] { $n } ошибка
        [few] { $n } ошибки
       *[many] { $n } ошибок
    }
vsearch-rows = { $n } { $n ->
        [one] строка
        [few] строки
       *[many] строк
    }
vsearch-open-tip = Открыть строки: WHERE { $filter }
vsearch-no-schemas = Нет схем для поиска
vsearch-not-connected = Подключение не открыто

## SQL-консоль

console-run = Выполнить запрос под курсором или выделение (Ctrl+Enter)
console-run-script = Выполнить весь скрипт (Alt+X)
console-saved = Сохранено: { $path }
console-save-failed = Не удалось сохранить: { $error }
console-pick-connection = Выберите подключение
console-connection-tip = Подключение консоли
results-title = Результаты
results-log = Вывод
results-unpin = Открепить
results-pin = Закрепить
results-running = Выполняется… { $time }
results-loading = Загрузка… { $time }
results-refresh-blocked = Обновление недоступно: повторное выполнение запроса может изменить данные
results-refresh = Выполнить запрос этой вкладки ещё раз
results-copy-page-excel = Копировать страницу как TSV (вставляется в Excel)
results-copied-rows = Скопировано строк: { $n }
results-export-tip = Экспорт данных… (CSV, Excel, SQL INSERT / UPDATE)
results-log-empty = Здесь появится журнал выполнения запросов
results-hide = Скрыть панель результатов (Ctrl+R)
script-title = Скрипт-{ $n }
result-title = Результат { $n }
console-need-connection = Выберите подключение для скрипта
console-nothing-to-run = Нечего выполнять: курсор не на запросе
console-enter-password = Введите пароль и повторите запуск
console-cancel-sent = Отправлен запрос на отмену

## Вкладка таблицы

columns-name = Колонка
columns-type = Тип
columns-default = По умолчанию
columns-key = Ключ
columns-nullable-yes = да
table-view-data = Данные
table-view-columns = Колонки
table-copy-ddl = Копировать DDL
table-ddl-copied = DDL скопирован
table-cannot-match = не удалось сопоставить результат с таблицей
table-kind-readonly = { $kind } — только чтение
table-loading-columns = Загружаю описание колонок…
table-filter-hint = условие, например id > 10
table-copy-page = Копировать страницу как TSV
table-count-failed = Не удалось посчитать строки: { $error }

## Главное окно

welcome-drop-hint = Файл SQLite можно просто перетащить в окно
menu-main = Главное меню
menu-settings = Настройки…
menu-theme = Тема…
menu-light-theme = Светлая тема
menu-dark-theme = Тёмная тема
menu-about = Горячие клавиши и о программе
menu-exit = Выход
toolbar-settings = Настройки… (Ctrl+Alt+S)
crumb-no-connection = Без подключения
crumb-consoles = Консоли

## Диалоги

rename-script-title = Переименовать скрипт
delete-connection-title = Удалить подключение?
delete-connection-text = «{ $name }» будет удалено из списка. Сама база данных не изменится.
password-title = Пароль
password-connection = Подключение «{ $name }»
value-viewer-title = Значение: { $title }
edit-preview-title = Предпросмотр изменений
edit-preview-prod-warning = Боевая база (красная метка): проверьте подключение, таблицу и каждый запрос — записать можно только отсюда
edit-preview-saving = Записываю…
edit-preview-save-prod = Записать в боевую базу
edit-preview-apply = Применить
edit-preview-apply-deletes = Удалить { $n } { $n ->
        [one] строку
        [few] строки
       *[many] строк
    } и применить
edit-preview-deletes-warning = Будет удалено { $n } { $n ->
        [one] строка
        [few] строки
       *[many] строк
    } — после записи их не вернуть. Строка удалится, только если все её значения в базе совпадают с показанными; иначе не запишется весь пакет.
edit-preview-copy-sql = Копировать SQL
close-unsaved-title = Отбросить несохранённые изменения?
close-unsaved-tab = Во вкладке «{ $name }» есть изменения, которые не записаны в базу. Если закрыть её, они пропадут. Чтобы записать их, нажмите «Отмена», затем Ctrl+Enter.
close-unsaved-result = В результате «{ $name }» есть изменения, которые не записаны в базу. Если закрыть его, они пропадут. Чтобы записать их, нажмите «Отмена», затем Ctrl+Enter.
close-unsaved-tabs = В закрываемых вкладках есть изменения, которые не записаны в базу. Если закрыть вкладки, изменения пропадут.
close-unsaved-app = Есть изменения, которые не записаны в базу. Если выйти, они пропадут.
close-discard = Отбросить и закрыть
close-discard-quit = Отбросить и выйти

## О программе

about-version = Версия { $version } · Rust + egui
about-settings-file = Настройки: { $path }
hotkey-run = Выполнить запрос под курсором / выделение
hotkey-run-script = Выполнить весь скрипт
hotkey-new-console = Новая SQL-консоль
hotkey-results = Скрыть или показать панель результатов
hotkey-copy = Копировать выделенные ячейки
hotkey-double-click = По таблице — данные, по ячейке — изменить (или показать) значение
hotkey-edit = Изменить значение; при выделении в колонке — во всех ячейках
hotkey-range = Выделить диапазон в колонке; Ctrl+клик — отдельные ячейки
hotkey-select-column = Выделить всю колонку таблицы
hotkey-save = В таблице — записать изменения в БД
hotkey-undo = В таблице — отменить последнее изменение
hotkey-delete-rows = В таблице — пометить выделенные строки на удаление или снять отметку
hotkey-paste = В таблице — вставить значения из буфера обмена (Excel, TSV)
hotkey-open-value = В таблице — значение ячейки в отдельном окне (длинный текст, JSON)
hotkey-follow-key = В таблице — перейти к строке, на которую ссылается внешний ключ
hotkey-key-add-sort = Shift+клик по заголовку
hotkey-add-sort = В таблице — сортировка по нескольким колонкам
hotkey-add-row = В таблице — добавить строку в конец
hotkey-clone-rows = В таблице — клонировать выделенные строки
hotkey-close-tab = По вкладке — закрыть
hotkey-settings = Настройки: шрифты, масштаб
hotkey-code-size = Над редактором или таблицей — размер шрифта кода
hotkey-zoom = Масштаб всего окна
hotkey-find = Поиск: в скрипте или в таблице — там, где фокус
hotkey-replace = Поиск и замена в скрипте
hotkey-find-next = Следующее / предыдущее совпадение
hotkey-goto-column = Перейти к колонке таблицы по имени
hotkey-key-double-click = Двойной клик
hotkey-key-edit = F2 / Enter / ввод
hotkey-key-range = Shift+клик, протяжка
hotkey-key-middle = Средняя кнопка
hotkey-key-wheel = Ctrl+колесо
hotkey-comment = В редакторе SQL — закомментировать строки или снять комментарий
hotkey-block-comment = Обернуть выделенное в блочный комментарий или снять его
hotkey-duplicate-line = В редакторе SQL — дублировать строку или выделенное
hotkey-delete-line = В редакторе SQL — удалить строку
hotkey-move-line = Перенести строки вверх или вниз
hotkey-redo = Вернуть отменённое (Ctrl+Y в редакторе SQL удаляет строку)
hotkey-format = Оформить SQL: выделенное или весь скрипт
hotkey-case = Сменить регистр: заглавные / строчные
hotkey-extend-selection = Расширить выделение: слово, выражение, скобки, запрос — и обратно
hotkey-expand-star = На * в SELECT — список колонок
hotkey-key-goto-object = Ctrl+B / Ctrl+клик
hotkey-goto-object = По имени таблицы или колонки — открыть таблицу
hotkey-quick-doc = Колонки таблицы под курсором
hotkey-goto-table = Перейти к таблице по имени
hotkey-history = История запросов
hotkey-key-drag = Перетащить из дерева
hotkey-drag-name = Имя таблицы, колонки или функции — в SQL; подключение — на папку
hotkey-paste-url = Над деревом — новое подключение из строки подключения в буфере

## Настройки

settings-title = Настройки
settings-section-ui = Интерфейс
settings-font = Шрифт
settings-size = Размер
settings-section-code = Редактор и таблицы
settings-font-proportional = Шрифт не моноширинный: цифры в колонках таблицы могут не выравниваться по разрядам
settings-wheel-hint = Ctrl+колесо мыши над редактором или таблицей тоже меняет размер
settings-smoothing = Сглаживание
settings-smoothing-auto = Авто
settings-smoothing-crisp = Чёткое
settings-smoothing-soft = Мягкое
settings-smoothing-hint = В режиме «Авто» при масштабе экрана 100% используется чёткое сглаживание, при 125% и выше — мягкое
settings-section-window = Окно
settings-zoom = Масштаб
settings-zoom-hint = Масштаб увеличивает всё сразу, включая иконки. Клавиши: Ctrl+Plus, Ctrl+Minus, Ctrl+0.
settings-reset = Сбросить по умолчанию
font-auto = Авто
font-auto-used = Авто ({ $font })
font-monospace = Моноширинные
font-proportional = Пропорциональные
size-default = по умолчанию
preview-ui-sample = Базы данных · Результаты · Подключение
preview-sql-sample =
    SELECT id, name FROM customers
    WHERE city = 'Алматы'; -- пример
font-builtin = Встроенный

## Пароли

secrets-store-windows = Пароль хранится в Диспетчере учётных данных Windows
secrets-store-macos = Пароль хранится в связке ключей macOS
secrets-store-linux = Пароль хранится в хранилище паролей системы
secrets-unavailable-tip =
    В системе нет хранилища паролей, поэтому пароль будет запрашиваться при подключении.
    { $reason }
secrets-verify-failed = сохранённый пароль не читается обратно
secrets-read-failed = Не удалось прочитать пароль из системного хранилища: { $error }
secrets-save-failed = Пароль не сохранён в системном хранилище: { $error }
secrets-delete-failed = Не удалось удалить пароль из системного хранилища: { $error }
secrets-migrated = { $n ->
        [one] Пароль { $n } подключения перенесён
       *[other] Пароли { $n } подключений перенесены
    } из файла настроек в системное хранилище
secrets-migrate-failed = Не удалось перенести пароли в системное хранилище ({ $n }), они остались в файле настроек: { $error }
secrets-legacy-kept = Пароли подключений ({ $n }) остались в файле настроек открытым текстом: в системе нет хранилища паролей ({ $reason })

## Скрипты

scripts-verify-failed = записанный файл не совпадает с текстом скрипта
scripts-save-failed = Не удалось сохранить скрипт { $file }: { $error }
scripts-missing = Не найдены файлы скриптов, их вкладки не открыты: { $files }
scripts-migrated = { $n ->
        [one] { $n } скрипт перенесён
        [few] { $n } скрипта перенесены
       *[many] { $n } скриптов перенесены
    } из файла настроек в отдельные файлы: { $dir }
scripts-migrate-failed = Не удалось сохранить скрипты отдельными файлами ({ $n }), они остались в файле настроек: { $error }
scripts-rename-exists = Файл { $file } уже есть — выберите другое имя
scripts-rename-failed = Не удалось переименовать файл скрипта: { $error }
scripts-dir-open-failed = Не удалось открыть папку скриптов: { $error }
menu-open-script = Открыть скрипт…
menu-scripts-folder = Папка скриптов
menu-history = История запросов
menu-goto-table = Перейти к таблице…
tabs-script-file-tip =
    { $path }
    Двойной клик — переименовать
console-save-copy = Сохранить копию в .sql…

## Настройки подключения: параметры, SSH/SSL, сеансы

conn-page-general = Общие
conn-page-options = Параметры
conn-page-ssh-ssl = SSH/SSL
conn-ssl-verify-ca = Проверять центр сертификации
conn-ssl-verify-full = Проверять центр и имя сервера
conn-need-ssh-config = Выберите или создайте SSH-конфигурацию
conn-opt-read-only = Только чтение
conn-opt-read-only-tip = Сеанс открывается только для чтения: сервер отклонит изменения, а правка таблиц выключена
conn-opt-tx = Транзакции
conn-opt-tx-tip =
    Автоматически — каждый запрос и каждая запись правок из таблицы фиксируются сразу.
    Вручную — запросы консоли и записанные правки идут в открытой транзакции, пока не нажмёте «Зафиксировать» или «Откатить».
    Это режим по умолчанию: у консоли и над таблицей его можно сменить на панели.
conn-tx-auto = Автоматически
conn-tx-manual = Вручную
conn-opt-switch = Схема консоли
conn-opt-switch-tip =
    Автоматически — у каждой консоли своя схема, она восстанавливается перед каждым запуском.
    Вручную — выбор схемы сразу меняет текущую схему сеанса.
    Не переключать — выбора схемы в консоли нет.
conn-switch-auto = Автоматически
conn-switch-manual = Вручную
conn-switch-off = Не переключать
conn-opt-not-sqlite = Для SQLite не нужно
conn-opt-time-zone = Часовой пояс
conn-opt-time-zone-hint = как на сервере
conn-opt-time-zone-tip = Название (Europe/Moscow) или смещение (+03:00). MySQL понимает названия, только если на сервере загружены таблицы часовых поясов.
conn-opt-time-zone-pick = Выбрать часовой пояс
conn-opt-time-zone-server = Как на сервере
conn-opt-time-zone-local = Как на этом компьютере ({ $offset })
conn-opt-keep-alive = Проверять связь каждые
conn-opt-auto-disconnect = Отключаться после простоя
conn-opt-auto-disconnect-tip = Сеанс без запросов закрывается; если в нём открыта транзакция — не закрывается
conn-opt-seconds = с
conn-opt-sessions = Сеансы
conn-sessions-single = Один сеанс
conn-sessions-introspection = Отдельный для структуры
conn-sessions-dedicated = Свой у каждой консоли
conn-opt-sessions-tip =
    Один сеанс — консоли, таблицы и дерево работают в одном подключении к серверу.
    Отдельный для структуры — дерево, колонки и DDL читаются во втором сеансе: долгий запрос им не мешает.
    Свой у каждой консоли — у каждой консоли свои транзакции, схема и временные таблицы; долгий запрос в одной не держит другие.
conn-opt-sessions-memory = База в памяти существует только в одном сеансе
conn-opt-startup = Скрипт запуска
conn-opt-startup-hint = SET … ;
conn-opt-startup-tip = Выполняется в каждом новом сеансе сразу после подключения. Ошибка в нём — ошибка подключения.
conn-ssh-section = SSH
conn-ssh-use = Через SSH-туннель
conn-ssh-config = Конфигурация
conn-ssh-none = не выбрана
conn-ssh-edit = Изменить SSH-конфигурацию…
conn-ssh-new = Новая SSH-конфигурация…
conn-ssh-copy = Копия SSH-конфигурации…
conn-ssh-local-port = Локальный порт
conn-ssh-port-auto = <авто>
conn-ssh-local-port-tip = Порт на этом компьютере, через который идёт туннель; 0 — любой свободный
conn-ssl-section = SSL
conn-ssl-use = Использовать SSL
conn-ssl-mode = Режим
conn-ssl-ca = Сертификат центра
conn-ssl-ca-hint = файл .pem / .crt
conn-ssl-cert-files = Сертификаты
conn-ssl-key-files = Ключи
conn-ssl-system-roots = Доверять системным сертификатам
conn-ssl-system-roots-tip = Кроме файла центра сертификации — сертификаты, которым доверяет Windows
conn-ssl-system-roots-off = Нужно только при проверке сертификата сервера
conn-ssl-system-roots-mysql = Для MySQL доверие задаётся только файлом центра сертификации
conn-ssl-client-cert = Сертификат клиента
conn-ssl-client-key = Ключ клиента
conn-ssl-client-key-hint = если ключ не в файле сертификата
conn-ssl-key-password = Пароль ключа
conn-ssl-key-password-tip = Нужен для сертификата в формате PKCS#12 (.p12, .pfx)
conn-ssl-hint = Сертификат клиента: PEM с ключом (PKCS#8 или PKCS#1) или архив PKCS#12 (.p12, .pfx) с паролем.
conn-ssl-hint-mysql = Сертификат клиента для MySQL — только архив PKCS#12 (.p12, .pfx).
conn-time-zone-failed = Не удалось установить часовой пояс «{ $zone }»: { $error }
conn-startup-failed =
    Ошибка в скрипте при подключении:
    { $sql }
    { $error }
conn-read-only-failed = Не удалось включить режим только для чтения: { $error }
conn-idle-closed = отключено после простоя ({ $secs } с)
conn-lost = связь потеряна: { $error }
db-read-only = Подключение только для чтения: изменения не записываются
db-schema-switch-failed = Не удалось сделать схему «{ $schema }» текущей: { $error }
edit-read-only = Подключение только для чтения
close-open-tx-tab = В консоли «{ $name }» открыта транзакция. Если закрыть консоль, её изменения будут отменены. Чтобы сохранить их, нажмите «Отмена», затем «Зафиксировать».
close-open-tx-data = Правки из вкладки «{ $name }» записаны в транзакцию, но не зафиксированы. Если закрыть вкладку, транзакция будет откачена — вместе со всем, что выполнено в ней из других вкладок. Чтобы сохранить изменения, нажмите «Отмена», затем «Зафиксировать».
console-commit = Зафиксировать транзакцию (COMMIT)
console-rollback = Откатить транзакцию (ROLLBACK)
console-tx-none = Транзакция не открыта
console-tx-open = Транзакция
console-tx-tip = Изменения видны другим сеансам только после фиксации
console-tx-done = Выполнено: { $sql }
tx-button-auto = Фиксация: авто
tx-button-manual = Фиксация: вручную
tx-auto-tip = Каждый запрос фиксируется сразу
tx-manual-tip = Изменения копятся в транзакции, пока не нажмёте «Зафиксировать» или «Откатить»
console-tx-mode-tip = Режим транзакций консоли. По умолчанию — как в настройках подключения
data-tx-mode-tip =
    Режим транзакций для правок в таблице. Автоматически — записанные изменения сразу фиксируются.
    Вручную — остаются в открытой транзакции, пока не нажмёте «Зафиксировать» или «Откатить».
    По умолчанию — как в настройках подключения.
tx-still-open = Транзакция остаётся открытой: зафиксируйте или откатите её
tx-commit-dirty = Сначала запишите правки из таблицы в транзакцию (Ctrl+Enter), затем фиксируйте
tx-rollback-stale = Транзакция откачена, но данные здесь не перечитаны и могут не совпадать с базой — обновите их или запустите запрос заново
console-schema-default = Схема
console-schema-tip-auto = Схема консоли: становится текущей перед каждым запуском
console-schema-tip-manual = Текущая схема сеанса
console-schema-none = Схем нет
console-schema-loading = Читаю список схем…
console-schema-connecting = Подключаюсь…
password-ssh-title = Пароль SSH
password-ssh = SSH { $target }
password-ssh-key-title = Парольная фраза ключа SSH
password-ssh-key = Ключ для SSH { $target }
password-ssl-key-title = Пароль ключа SSL
password-ssl-key = Сертификат клиента подключения «{ $name }»

ssh-dialog-new = Новая SSH-конфигурация
ssh-dialog-edit = SSH-конфигурация
ssh-field-auth = Вход
ssh-auth-password = Пароль
ssh-auth-key = Ключ
ssh-auth-agent = Агент (OpenSSH, Pageant)
ssh-field-key = Файл ключа
ssh-field-passphrase = Парольная фраза
ssh-passphrase-hint = если ключ зашифрован
ssh-save-passphrase = Сохранить парольную фразу
ssh-agent-hint = Ключи берутся из агента OpenSSH для Windows или Pageant
ssh-test = Проверить SSH
ssh-delete = Удалить
ssh-delete-used = Конфигурацией пользуются другие подключения
ssh-test-ok = SSH: вход выполнен ({ $who })
ssh-test-ok-new-key =
    SSH: вход выполнен ({ $who })
    Ключ сервера запомнен: { $fingerprint }
ssh-timeout = SSH { $host }: сервер не ответил вовремя
ssh-local-port-failed = Не удалось занять локальный порт { $port }: { $error }
ssh-channel-failed = SSH: не удалось открыть канал к { $target }: { $error }
ssh-host-certificate = SSH: вход по сертификату сервера не поддерживается
ssh-host-key-changed =
    SSH { $host }: ключ сервера изменился. Это может быть подмена сервера.
    Новый ключ: { $fingerprint }
    Если смена ожидаема, удалите строку { $line } в файле { $file }.
ssh-known-hosts-failed = SSH: не удалось прочитать или записать { $file }: { $error }
ssh-connect-failed = SSH: не удалось подключиться к { $host }: { $error }
ssh-auth-error = SSH: ошибка входа: { $error }
ssh-key-encrypted = Ключ SSH зашифрован: укажите парольную фразу
ssh-key-passphrase-wrong = Неверная парольная фраза ключа SSH: { $error }
ssh-key-read-failed = Не удалось прочитать ключ SSH { $file }: { $error }
ssh-auth-failed = SSH: сервер не принял вход { $who } ({ $method })
ssh-agent-failed = Агент SSH: { $error }
ssh-agent-empty = В агенте SSH нет ключей
ssh-agent-unavailable =
    Агент SSH недоступен.
    OpenSSH: { $openssh }
    Pageant: { $pageant }
ssh-config-missing = SSH-туннель включён, но конфигурация не выбрана

tls-no-trust = Для проверки сертификата сервера укажите сертификат центра или разрешите системное хранилище
tls-setup-failed = Не удалось настроить SSL: { $error }
tls-mysql-full-over-ssh = MySQL через SSH-туннель не может проверить имя сервера: выберите «Проверять центр сертификации»
tls-mysql-needs-pkcs12 = Для MySQL сертификат клиента нужен в формате PKCS#12 (.p12, .pfx)
tls-file-read-failed = Не удалось прочитать { $file }: { $error }
tls-ca-bad = Сертификат центра { $file } не читается: { $error }
tls-ca-empty = В файле { $file } нет сертификатов
tls-pkcs12-bad = Не удалось открыть { $file } (неверный пароль?): { $error }
tls-client-cert-empty = В файле { $file } нет сертификата клиента
tls-key-not-pem = Ключ { $file } не в формате PEM
tls-client-key-bad = Ключ клиента не подходит: { $error }
tls-key-encrypted = Зашифрованный PEM-ключ не поддерживается: используйте ключ без пароля или PKCS#12
tls-key-ec = Ключ EC в формате SEC1 не поддерживается: преобразуйте его в PKCS#8 (openssl pkcs8 -topk8 -nocrypt)
tls-key-unknown = В файле ключа не найден закрытый ключ PEM
conn-save-password = Сохранить пароль

## План запроса (EXPLAIN)

console-explain = План запроса под курсором, без выполнения (Ctrl+Shift+E)
console-explain-analyze-pg = Анализ: выполнить запрос под курсором и показать план с фактическим временем и числом строк (Ctrl+Shift+A). Изменения запроса откатываются (ROLLBACK)
console-explain-analyze-my = Анализ: выполнить запрос под курсором и показать план с фактическим временем и числом строк (Ctrl+Shift+A). Запрос на запись не выполняется — для него будет оценка
hotkey-explain = План запроса под курсором (без выполнения)
hotkey-explain-analyze = Анализ запроса под курсором (план с выполнением)
results-plan = План
decimal-separator = ,
thousands-separator = { "\u202F" }
plan-unit-b = { $v } Б
plan-unit-kb = { $v } КБ
plan-unit-mb = { $v } МБ
plan-unit-gb = { $v } ГБ
plan-unit-ms = { $v } мс
plan-unit-s = { $v } с
plan-pct = { $v } %
plan-parse-failed = Не удалось разобрать ответ сервера: { $error }
plan-empty-query = Нет запроса, для которого строить план
plan-empty-answer = Сервер не вернул план
plan-rollback-failed = План построен, но откатить изменения не удалось: { $error }
plan-log-done = План построен за { $time }
plan-note-rolled-back = Запрос выполнен ради плана, его изменения откачены.
plan-note-write-estimate = Запрос изменяет данные. В MySQL и MariaDB ради плана он не выполняется — показана оценка без выполнения.
plan-note-old-mysql = { $version } не умеет EXPLAIN ANALYZE (нужен MySQL 8.0.18 или новее) — показана оценка без выполнения.
plan-note-sqlite = SQLite сообщает только способ чтения таблиц: без стоимости, числа строк и времени.
plan-sqlite-empty = SQLite не показал шагов плана: запрос не читает таблиц или очищает таблицу целиком (DELETE без WHERE)

plan-building = Строится план…
plan-rerun = Построить план этого запроса заново
plan-mode-estimate = Оценка
plan-mode-estimate-tip = План без выполнения запроса: оценки планировщика
plan-mode-analyze = С выполнением
plan-mode-analyze-tip-pg = Выполнить запрос и показать фактические время и число строк. Изменения запроса откатываются (ROLLBACK)
plan-mode-analyze-tip-my = Выполнить запрос и показать фактические время и число строк. Запрос на запись не выполняется — для него будет оценка
plan-compare = Сравнить с предыдущим
plan-compare-tip = Сравнить с предыдущим планом этой консоли: время, стоимость, чтение и способ чтения таблиц
plan-raw = Ответ сервера
plan-copy-raw = Скопировать ответ сервера
plan-copied-raw = Ответ сервера скопирован
plan-copied-query = Запрос скопирован
plan-col-op = Операция
plan-col-self = Собственное время
plan-col-self-cost = Доля стоимости
plan-col-rows = Строк: факт / оценка
plan-col-est-rows = Строк (оценка)
plan-col-loops = Проходов
plan-col-cost = Стоимость
plan-col-io = Чтение
plan-never-executed = не выполнялся
plan-expand-all = Развернуть всё
plan-collapse-all = Свернуть всё
plan-find = Найти в запросе
plan-find-tip = Выделить таблицу в тексте запроса (двойной щелчок по узлу)
plan-find-missing = Запрос в консоли изменился — таблица не найдена
plan-open-table = Открыть таблицу
plan-sum-exec = Выполнение: { $time }
plan-sum-estimate = Оценка без выполнения
plan-sum-planning = Планирование: { $time }
plan-sum-jit = JIT: { $time }
plan-sum-triggers = Триггеры: { $time }
plan-sum-cost = Стоимость: { $cost }
plan-sum-io = Прочитано: { $read } с диска, { $hit } из кэша
plan-details-empty = Выберите узел плана, чтобы увидеть подробности
plan-d-time = Время с вложенными
plan-d-self = Собственное время
plan-d-rows = Строк (факт)
plan-d-est = Строк (оценка)
plan-d-under = в { $factor } раз меньше факта
plan-d-over = в { $factor } раз больше факта
plan-d-loops = Проходов
plan-d-cost = Стоимость
plan-d-removed = Отброшено фильтром
plan-d-io = Чтение: кэш / диск
plan-d-filter = Условие
plan-d-props = Все свойства узла
plan-d-table = Таблица
plan-d-table-stats = около { $rows } строк, { $size }
plan-d-table-rows = около { $rows } строк
plan-d-analyzed = статистика от { $when }
plan-d-never-analyzed = статистика не собиралась
plan-d-indexes = Индексы
plan-d-no-indexes = Индексов нет
plan-tips = Советы
plan-tips-none = Явных проблем в плане не видно
plan-tip-insert = Вставить в консоль
plan-tip-insert-tip = Вставить запрос в консоль после текущего; сам он не выполняется
plan-tip-copy = Копировать
plan-tip-open-tx = В консоли открыта транзакция, а эта команда внутри транзакции не выполняется. Сначала зафиксируйте или откатите транзакцию.
plan-cmp-metric = Показатель
plan-cmp-before = Было
plan-cmp-after = Стало
plan-cmp-change = Изменение
plan-cmp-exec = Время выполнения
plan-cmp-planning = Планирование
plan-cmp-cost = Стоимость
plan-cmp-read = Чтение с диска
plan-cmp-hit = Чтение из кэша
plan-cmp-rows = Строк в результате
plan-cmp-access = Как читаются таблицы
plan-cmp-access-same = Способ чтения таблиц не изменился
plan-cmp-heavy = Самые тяжёлые операции
plan-cmp-other-query = Планы построены для разных запросов.
plan-cmp-mixed = Один план построен с выполнением, другой — без: время сравнивать нельзя.

plan-tip-sort-disk = Сортировка не поместилась в память и ушла на диск ({ $size }). С большим work_mem она пройдёт в памяти.
plan-tip-hash-batches = Хеш-таблица не поместилась в память и разбита на { $batches } частей. С большим work_mem она уместится целиком.
plan-tip-hashagg-disk = Группировка не поместилась в память и сбросила на диск { $size }. С большим work_mem она пройдёт в памяти.
plan-tip-temp-files = Операция пишет временные файлы: { $size }.
plan-tip-misestimate-under = Планировщик ждал { $est } строк, а пришло { $act } — в { $factor } раз больше. С такой ошибкой он может выбрать неподходящее соединение или порядок таблиц.
plan-tip-misestimate-over = Планировщик ждал { $est } строк, а пришло { $act } — в { $factor } раз меньше. С такой ошибкой он может выбрать неподходящее соединение или порядок таблиц.
plan-tip-misestimate-table = Если статистика таблицы устарела, обновите её.
plan-tip-misestimate-join = Частая причина — связанные между собой колонки условий: планировщик считает их независимыми.
plan-tip-misestimate-histogram = Гистограмма по колонкам условия покажет планировщику, как распределены значения.
plan-tip-filter-scan = Таблица { $table } читается целиком, а фильтр отбрасывает { $pct } % строк ({ $removed } из { $read }).
plan-tip-scan-estimate = Таблица { $table } (около { $rows } строк) читается целиком ради условия.
plan-tip-index-candidate = Индекс по { $columns } позволит читать только нужные строки.
plan-tip-index-unused = Индекс { $index } по { $column } есть, но планировщик его не выбрал: условие отбирает слишком много строк, колонка обёрнута в функцию или приведение типа, либо устарела статистика.
plan-tip-filter-index = Индекс { $index } находит лишние строки: фильтр после него отбрасывает { $pct } % ({ $removed }). Индекс, в который входят и колонки фильтра, отберёт строки сразу.
plan-tip-loop-scan = Таблица { $table } читается целиком { $loops } раз — для каждой строки внешнего входа соединения.
plan-tip-lossy = Битовая карта не поместилась в work_mem и стала неточной: { $blocks } страниц перепроверены целиком.
plan-tip-heap-fetches = Index Only Scan { $fetches } раз сходил в таблицу: карта видимости устарела. VACUUM обновит её.
plan-tip-workers = Параллельных процессов запущено { $launched } из { $planned }: свободных не хватило (max_parallel_workers).
plan-tip-sqlite-auto-index = SQLite строит временный индекс при каждом выполнении запроса. Постоянный индекс избавит от этого.
plan-tip-sqlite-temp-btree = Временное B-дерево для { $what }: строки упорядочиваются отдельно, без индекса.
plan-tip-sqlite-correlated = Коррелированный подзапрос выполняется заново для каждой строки внешнего запроса.
plan-tip-sqlite-scan = Таблица { $table } ({ $rows } строк) читается целиком.
plan-tip-never-analyzed = Для таблицы { $table } ни разу не собиралась статистика: планировщик угадывает число строк.
plan-tip-stale-stats = Статистика таблицы { $table } устарела: после последнего ANALYZE изменено { $pct } % строк.
plan-tip-dead-rows = В таблице { $table } { $pct } % мёртвых строк, и чтение проходит и по ним. VACUUM освободит место.
plan-tip-jit = JIT-компиляция заняла { $time } — { $pct } % времени запроса. Коротким запросам она не окупается.
plan-tip-fk-trigger = Проверка внешнего ключа { $name } заняла { $time } ({ $pct } % времени). Обычно помогает индекс по колонкам ключа в ссылающейся таблице.
plan-tip-trigger = Триггер { $name } занял { $time } ({ $pct } % времени запроса).
plan-tip-cache = { $pct } % страниц ({ $size }) прочитано с диска, а не из кэша. Повторный запуск обычно быстрее.

plan-op-full-scan = Читает все строки таблицы подряд. Хорошо для маленьких таблиц или когда нужна большая часть строк.
plan-op-index-only = Берёт данные прямо из индекса, не заходя в таблицу.
plan-op-bitmap-index = Собирает по индексу карту страниц, где лежат нужные строки.
plan-op-bitmap-heap = Читает страницы таблицы по карте, собранной индексом, в порядке их расположения на диске.
plan-op-auto-index = SQLite строит временный индекс на время запроса.
plan-op-index-scan = Находит нужные строки по индексу.
plan-op-nested-loop = Для каждой строки внешнего входа ищет пары во внутреннем. Хорош, когда внешних строк мало, а внутренние находятся по индексу.
plan-op-hash-join = Строит хеш-таблицу по одному входу и ищет в ней строки другого. Хорош для больших соединений без подходящего индекса.
plan-op-merge-join = Сливает два входа, упорядоченных по ключу соединения.
plan-op-hash = Строит хеш-таблицу для соединения.
plan-op-sort = Упорядочивает строки. Если они не помещаются в память — пишет на диск.
plan-op-aggregate = Группирует строки и считает агрегаты.
plan-op-limit = Отдаёт первые строки и останавливает чтение.
plan-op-gather = Собирает строки от параллельных процессов.
plan-op-materialize = Сохраняет промежуточный результат, чтобы читать его повторно.
plan-op-memoize = Запоминает результаты внутреннего входа для повторяющихся ключей.
plan-op-filter = Отбрасывает строки, не подходящие под условие.
plan-op-cte = Читает результат CTE (WITH).
plan-op-modify = Изменяет строки таблицы.
