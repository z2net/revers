# Сторонние компоненты

[English](../../../third-party/README.md) · [简体中文](../../zh/third-party/README.md)

Эти компоненты распространяются на собственных условиях. [Лицензия Revers](../../../LICENSE) распространяется
на оригинальные материалы Revers в пределах прав их авторов и не меняет условия сторонних лицензий.

## ghidra-decompiler

Локальная копия Rust-порта ghidra-decompiler версии 2.1.0 с ревизии 268c3a4.
Встроенные файлы языков SLEIGH происходят из ревизии Ghidra d6192cb3f9 согласно NOTICE пакета.
[Пакет 2.1.0](https://crates.io/crates/ghidra-decompiler/2.1.0) ·
[Ревизия порта](https://github.com/koute/ghidra-decompiler/tree/268c3a406d8d964bc00ae2ead4d3e1e1373aaa27).

Пакет поставляется на условиях Apache License 2.0. Сохраняйте его LICENSE и NOTICE при передаче
локальной копии. В NOTICE указан вклад NSA и происхождение материалов, встроенных в пакет.
[LICENSE](../../../third-party/ghidra-decompiler/LICENSE) · [NOTICE](../../../third-party/ghidra-decompiler/NOTICE).

В `languages/` лежат спецификации `.cspec`, `.ldefs`, `.pspec` и скомпилированные описания SLEIGH
`.sla` из этой поставки. `src/embedded_languages.rs` включает эти файлы при сборке, поэтому каталог
спецификаций, LICENSE и NOTICE передаются вместе с портом.
[Лицензия Ghidra на исходной ревизии](https://github.com/NationalSecurityAgency/ghidra/blob/d6192cb3f900f74152a4eeec1aa6758b6143b093/LICENSE).

Локальные изменения отмечены в исходниках комментариями `Revers`. В таблице перечислены файлы с этими отметками.

| Модули в `ghidra-decompiler/src` | Локальные изменения |
|---|---|
| `loadimage.rs`, `object_arch.rs`, `program.rs` | Program и ObjectLoadImage используют рабочий снимок через ImageSource. Метаданные объекта читаются отдельно. Существующие конструкторы доступны. |
| `context.rs`, `sleigh.rs`, `slghpattern.rs`, `translate.rs` | Предварительное чтение ограничено доступным исполняемым префиксом. Выбор конструктора проверяет контекст и значащие байты. Совместная выдача P-code с delay slot помечается, когда адрес каждой операции не определён. |
| `sleigh_arch.rs` | Точный поиск явно указанного compiler и запрос наличия встроенной спецификации без копирования её содержимого. |
| `architecture.rs`, `flow.rs`, `funcdata/mod.rs`, `op.rs` | Подтверждённые адреса привязываются к операциям при переводе машинных инструкций. Синтетические операции без подтверждённого источника остаются без адреса. |
| `prettyprint.rs`, `prettyprint/source_trace.rs`, `program.rs`, `program/pseudocode.rs` | Метки фиксируются в итоговом тексте псевдокода и разрешаются в адреса. Строковый и структурированный вывод используют один принтер. |

## Ресурсы и зависимости

Лицензии Catppuccin Blur, FantastIcons, IBM Plex Sans, MesloLGL Nerd Font Mono и IntoneMono Nerd Font
хранятся вместе с [ресурсами окна](../assets/README.md).

Cargo получает GPUI Kit 1.2.0 и связанные пакеты из реестра по `Cargo.lock`.
GPUI Kit и GPUI распространяются под Apache License 2.0. В пакете `gpui-kit-assets` файл `LICENSE-LUCIDE`
содержит условия ISC для Lucide и MIT для перечисленных в нём значков на основе Feather.
При распространении собранного приложения нужно учесть условия и уведомления включённых зависимостей.
[GPUI Kit](https://github.com/longbridge/gpui-kit#license)

Git Changes использует `git2` 0.22.0 и `libgit2-sys` 0.19.0+2.0.0 (MIT или Apache-2.0 для обёрток).
Реестровый пакет `libgit2-sys` собирает libgit2 2.0.0, GNU GPL v2 со специальным исключением для
компоновки. У включённых в libgit2 компонентов есть собственные лицензионные тексты. Копии Cargo
registry и готовые исполняемые файлы в исходное дерево Revers не входят.
[git2](https://docs.rs/crate/git2/0.22.0) · [лицензия libgit2](https://github.com/libgit2/libgit2/blob/v2.0.0/COPYING).

Для Windows Process Security Environment используется `mxc-sdk` 1.3.0 (MIT). Для настроек и карт клавиш
используется `jsonc-parser` 0.34.0 (MIT), для явной загрузки карт — `reqwest` 0.12.28 (MIT или Apache-2.0).
Карты Zed загружаются отдельно по действию пользователя и не входят в распространяемые исходники.
[mxc-sdk](https://docs.rs/crate/mxc-sdk/1.3.0) · [jsonc-parser](https://docs.rs/crate/jsonc-parser/0.34.0) ·
[reqwest](https://docs.rs/crate/reqwest/0.12.28) ·
[лицензия источника карт Zed](https://github.com/zed-industries/zed/blob/3b41dc26161f439597e42a189131869c46775d8c/LICENSE-GPL).

Переносимая поставка Bash для Windows использует GNU Bash, утилиты GNU и среду MSYS2 для Windows
на их собственных условиях. [Манифест пакетов MSYS2](../../../scripts/release/msys2-x64.json) указывает точные
бинарные пакеты и пакеты исходников. Пакеты команд — `bash`, `coreutils`, `grep`, `sed`, `findutils`
и `gawk`. Пакеты среды и библиотек — `msys2-runtime`, `libintl`, `libiconv`, `libpcre2_8`, `gcc-libs`,
`gmp`, `mpfr`, `libreadline` и `ncurses`. В манифесте указаны имена пакетов исходников,
например `gettext` для `libintl`, `pcre2` для `libpcre2_8`, `gcc` для `gcc-libs` и
`readline` для `libreadline`. В опубликованном Windows-архиве файл `licenses/msys2/COMPONENTS.md`
указывает тексты лицензий и пакеты исходников для входящих файлов. Используйте соответствующие
`revers-v<VERSION>-gnu-source.zip` и `SHA256SUMS` из того же выпуска.
