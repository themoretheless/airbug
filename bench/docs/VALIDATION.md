# Проверка прототипа 0.1.0

Проверено локально 2026-09-07 на macOS/Metal, Rust nightly 1.98. Это рабочий исследовательский прототип, не завершённая приёмка всей архитектуры.

## Вторая итерация: ещё 20 возможностей

Команды и отчёты описаны в [README](../README.md) и [REPORTS.md](REPORTS.md).

- 38 тестов workspace проходят: 26 библиотечных и 12 CLI. Строгий Clippy всех targets проходит. Проверены release-сборки CLI/библиотеки/examples.
- `.airbug-bench/workflow20/0-bench-workloads`: автоматическая сборка зарегистрированного target, 3 независимых процесса × 2 cases × 8 samples = 48 наблюдений. Общий lazy fixture, seed 42, CPU tags и throughput. Это smoke, не acceptance производительности; короткие samples отмечены предупреждением.
- Проверены worker profile overrides, exact/glob/tag selection и dry-run без workload; runner preview не создал output.
- CSV/JSONL сохранили 48 observations; note не изменила hash исходного Run. Bundle export/unpack восстановил точные bytes run.json; note доступна и с другим пустым store.
- HTML содержит SVG raw plots, throughput и заметку. Trend разделяет графики по context hash. Браузерная визуальная/интерактивная приёмка остаётся непроведённой после ранее полученного запрета browser URL policy; структурные тесты не выданы за визуальную проверку.
- `.airbug-bench/git-control-result/run`: 12 A/B пар двух локальных commits с известной добавленной sleep (1 ms → 3 ms), Regression. Исходные HEAD и незакоммиченный файл сохранились точно. Этот тест проверяет обнаружение контрольного эффекта, не скорость реального алгоритма.
- `.airbug-bench/git-isolation-result/run`: 6 пар с намеренно унаследованным общим `CARGO_TARGET_DIR`; сборки изолированы, общий путь не создан, binaries различны, Regression; исходный checkout сохранён.
- Negative tests: bundle traversal/tampering не создаёт output, unavailable не проходит при `--uncertainty record`, повторный CI export не перезаписывает файл.
- Финальный HTML: 6 SVG plots / 48 точек проверены XML-парсером, координаты конечные и внутри области графика; MiB/s присутствует в отчёте. Это структурная проверка. CI YAML успешно разобран YAML-парсером.
- CI-шаблон сформирован локально. В GitHub он не устанавливался и удалённый job не запускался. Использование hosted runner в шаблоне означает smoke, а не контролируемый performance gate.

## Итерация удобства

Добавлены и проверены init/discover/bench, baseline aliases, прогресс/ETA, parameter matrix, checked operations, HTML tables, declarative budgets и native Forma golden scenarios. Инструкция: [USABILITY.md](USABILITY.md).

- 28 тестов workspace прошли; строгий Clippy core/CLI и отдельного Forma adapter прошёл.
- Полный путь нового Cargo package: init сохранил TOML-комментарий, discover нашёл target, bench собрал и запустил 3 процесса / 3 размера input; baseline save/report/gate успешно использовали `@usability-main`. Артефакт `.airbug-bench/usability-first/0-usability-fixture-bench`.
- `.airbug-bench/forma-scenarios-v2`: 6 реальных сценариев × 3 процесса × 96 кадров = 1728 измеренных кадров; checkpoints до/после совпали точно. Image возвращает Unsupported.
- Просмотрены PNG static, hover, animation, scroll, resize и text. Это reference images текущей сборки, не независимый rendering oracle.
- `.airbug-bench/forma-goldens-v2` содержит 12 RGBA/PNG checkpoints. Бюджеты нулевых geometry uploads прошли для static/hover/animation.
- `.airbug-bench/forma-golden-negative`: один изменённый pixel в копии reference вызвал mismatch на pre-check frame 0, измерение не началось; сохранён Failed и stderr.
- HTML проверен тестом структуры и экранирования. Визуальная и интерактивная проверка браузером не выполнена: browser security policy запретила открытие локального файла.

## Автоматические проверки исходного прототипа

- `cargo test --workspace --offline`: 20 тестов успешно, включая реальные child processes success/failure/timeout, повреждённый protocol, immutable output, импорт Forma и неполный набор случаев.
- `cargo clippy --workspace --all-targets --offline -- -D warnings`: успешно.
- Release-сборки workspace, examples и отдельного Forma adapter: успешно.
- Контрактные тесты: свежий input, однократный Drop, lazy registration, неверные значения/availability, несовместимые окружения, missing pairs, zero baseline, независимость process-level единиц, escaped reports, failed realloc/shrink/zeroed allocation.
- Seeded Monte Carlo: 2000 IID uniform выборок проверяют coverage интервала медианы. Это ограниченная проверка; автокорреляция, дрейф и все распределения не покрыты.

## Реальные запуски

Артефакты хранятся локально в игнорируемой `.airbug-bench/`; они не входят в пакет библиотеки. Каждый run содержит план, SHA-256 бинарников и логи.

| Запуск | Проверка | Результат |
|---|---|---|
| `sort-aa-final` | 12 A/A пар, по 8 batches в двух sort cases | Оба результата Inconclusive; регрессия не объявлена |
| `control-ab` | 12 пар `/bin/sleep`, 10 ms против 30 ms | Regression, `compare --check` завершился кодом 1 |
| `cancel-check` | SIGINT во время sleep | Быстрый выход, сохранён cancelled |
| `forma-final` | Реальный renderer Forma, Metal, 3 процесса × 96 кадров после 20 warmup | Complete; 288 submit и 288 completed observations |
| `forma-final` budget | geometry.uploads ≤ 0 | Все 3 фазовых наблюдения прошли |
| `forma-gpu` | Запуск в окружении без доступного адаптера | Failed с диагностикой; ноль вместо недоступного измерения не записан |

Forma: медиана наблюдений CPU submit 41 µs, completed 1.302521 ms; 3936 Rust allocations за 96 кадров в каждом процессе, повторных geometry uploads — 0. Это диагностические числа для конкретного forced static offscreen scene с включённым atomic allocator instrumentation. Они не являются оконным FPS, GPU timestamp duration или доказательством ускорения Forma. Полезная работа контрольного A/B — добавленная process sleep, а не реальный алгоритм.

У A/A интервалы изменения: stable [-7.290%, 2.927%], unstable [-5.710%, 2.681%]. При пороге 5% этих данных недостаточно для заявления об эквивалентности. Один A/A прогон не измеряет общую частоту ложных срабатываний.

## Исторические границы первоначального прототипа

Этот раздел фиксирует состояние первой итерации 2026-09-07, а не текущие
ограничения. Macro DSL, GPU timestamps и window lifecycle были добавлены позже
(см. Final twenty ниже); история запусков теперь доступна в hub. Текущий API
атрибутов, включая параметры и setup, описан в [README](../README.md).
Сравнительные проверки overhead и устойчивости статистики остаются отдельной задачей.


- Жизненный цикл кадра и адаптер GPU-меток реализованы без зависимости от GPU (`airbug_bench::frames`, тесты на отказ от устаревших, повторных и перевёрнутых меток) и проверены end-to-end в `bench/integrations/forma` на физическом Apple M4 Max (Metal GPU + native `winit` window: 6 offscreen-сценариев × 3 процесса × 96 кадров, GPU timestamp replay, `--alloc-stacks` flamegraph и `bench-forma-window` 20 warmup + 96 кадров). Драйвер браузера — `scripts/browser-driver.cjs`. Golden comparison реализован для отдельных checkpoints; полная последовательность кадров не проверяется.
- На macOS ARM64 (Apple Silicon M4 Max) `airbug_bench::perf::PerfCounter` считает аппаратные `hw.instructions` и `hw.cycles` текущего потока через XNU `thread_selfcounts` (`kpc`) и `sw.page_faults` через `getrusage`, а `host.rs` измеряет реальную частоту ядра (`cpu_khz`) между процессами и её корреляцию со временем выполнения (`timing_vs_cpu_khz_r`).
- Allocator считает Rust process scope; нет OS RSS/CPU provider, thread-local allocator scope и отдельного phase peak. Lifetime peak явно отличается от phase peak.
- HTML автономный, с таблицей, фильтром, сортировкой и раскрытием contracts; живая история запусков доступна в `airbug-hub` (`#/run/<id>`).
- Сборка и тесты проверены на macOS ARM64 (Apple M4 Max) и в мультиплатформенном GitHub Actions CI (`ubuntu-latest`, `macos-latest`, `windows-latest` на Rust `1.96.0` и `stable`). На Unix убирается process group; на других ОС только непосредственный child.
- На Linux runner снимает между процессами частоту CPU, температуру и счётчик thermal throttle из sysfs (`host.json`); троттлинг или падение частоты на 10 % и более попадают в заметки запуска. На других платформах и в виртуальных машинах без этих файлов ничего не записывается. Модельно-зависимые регистры (MSR) не читаются.
- Runner lock исключает параллельные bench, но не другую нагрузку, температурный дрейф или изменения частот. После аварийного kill stale lock может требовать ручного удаления после проверки отсутствия runner.
- Окружение фиксируется частично. Для значимых настроек нужны explicit plan.env и contract; секреты в plan.env попадут в локальные артефакты. Автоматического редактирования system settings нет.
- Каждый JSON-файл запуска записывается атомарно (временный файл, fsync, жёсткая ссылка под итоговым именем, fsync каталога): файл либо целый, либо отсутствует, существующий не перезаписывается. Порядок фиксирован — `run.json`, затем `status-final.json`; наличие финального файла означает завершённый запуск, отсутствие — незавершённый. Каталог целиком одной операцией не публикуется: логи и `progress.json` читаются во время работы.
- Legacy importer намеренно принимает известную матрицу Forma, а не произвольные будущие схемы. Сохранённые aggregates не превращаются в raw frame samples.
- Устойчивость к систематическому дрейфу проверена детерминированным экспериментом (`bench/tests/drift.rs`): одинаковая нагрузка в обоих вариантах, машина к концу сессии медленнее на 16 %, шум ±1 %, 12 пар, 200 сессий. Расписание AB/BA, которое строит runner, — 0 ложных регрессий, оценка изменения не больше 0,85 %; блочное расписание (сначала все baseline, затем все candidate) — 200 из 200, оценка до 8,96 % при пороге 5 %. Собственная стоимость harness измерена примером `examples/method_overhead.rs`: одна и та же нагрузка (256 умножений-сложений, ~187 нс) в одном процессе попеременно измеряется рукописным циклом вокруг `Instant` и через `Suite::bench`; на Linux x86_64 в виртуальной машине разница медиан в трёх запусках — +0,65, +1,50 и +5,98 нс на операцию (+0,35 %, +0,80 %, +3,25 %). Разброс между запусками больше самой величины: машина шумная, и это одна нагрузка, а не граница для всех случаев. Та же нагрузка во внешнем crate с тремя harness (`cargo bench`, release, три раунда подряд): Criterion 0.8.2 — оценка 181,7 / 184,8 / 182,8 нс, Divan 0.1.21 — медиана 184,1 / 188,7 / 179,4 нс, Airbug — медиана 181,2 / 179,0 / 187,6 нс. Диапазоны перекрываются: различий между инструментами сверх шума машины не видно. Эффект instrumentation измерен отдельно (A/B/C ниже).

Открытые задачи собраны в [ROADMAP.md](../../ROADMAP.md). Архитектурные документы описывают также будущие возможности; для состояния реализации используйте README и этот файл.

## Final twenty — 2026-09-07

All 50 workspace tests/doctests and the Forma GPU-negative-result test passed. Strict all-target/all-feature Clippy passed in the core and standalone Forma workspaces. Build/check evidence uses the installed nightly toolchain, not an independent MSRV run.

New real Metal validation: 1,152 normal frames plus 1,152 GPU timestamp samples across six scenarios and two processes; final smoke added 576 of each with the final counter contracts. Real winit surface: exactly 96 measured frames, resize/occlusion observed, automatic exit verified. A queued extra redraw during shutdown was found and fixed. Cold text: two new workers, first completed frame with model/renderer/resource initialization and post-golden validation. Matrix: four Metal viewport/DPI combinations passed separate checked goldens; four DX12 combinations explicitly Unsupported. Reference PNGs were visually inspected, including expected clipping at 640 physical pixels / DPI 2.

Known 1 ms → 3 ms sleep regression was found in isolated committed snapshots with 12 independent pairs. A separate **synthetic protocol** 100 → 200 → 100 Git fixture produced `nonmonotonic` with no culprit. The search audits a bounded first-parent range rather than assuming monotonicity. PR Markdown was generated locally; no comment was sent.

Privacy tests cover streamed split literals, escaped secrets, allowlisted inheritance, metadata/log/bundle non-disclosure and bounded shutdown when an inherited log pipe stays open. Resume preserves the parent artifact; retention protects baselines and linked sessions and only quarantines eligible owned directories. Profiler replay was verified with `/usr/bin/time -l`; the initial sandbox-denied sysctl attempt remained Failed, then an authorized host run passed.

Instrumentation cost was measured in a balanced system/tracked/phase A/B/C experiment (36 processes, 8 samples each). Both corrected comparisons were Inconclusive at the 5% practical margin; no zero-overhead or universal coefficient claim is made. Pilot simulation uses independent confirmation data, 2,000 fixed-seed experiments; the budget extrapolation remains a heuristic, not a power guarantee.

Detailed feature contracts are in [README](../README.md) and [CHANGELOG](../CHANGELOG.md). Checksums are recorded in ignored `.airbug-bench/final20-evidence.json`. Raw artifacts are intentionally not committed. Window image goldens, compositor scanout/drop counts, non-Metal GPU success paths, actual query-device-failure recovery, remote CI execution and new browser visual validation are **not** established by these checks.

## Browser validation of a generated report — 2026-12-05

`bench/scripts/visual-acceptance.cjs` loaded documents of one real run of
`bench/examples/cache-benchmark.rs` (`cargo airbug-bench run --protocol --repetitions 20 -- --json
--profile quick`; 9 cases, 1 440 observations, 20 processes) in Chromium at 1280×900 and 390×844.
The example is a plain binary (`cargo build --release -p airbug-bench --example cache-benchmark`), not a
`[[bench]]` target, so it is built and handed to the runner instead of going through `cargo bench`.
Each document was re-rendered from the stored artifacts with the code under test: the run report
(`cargo airbug-bench bundle` → `report.html`), the summary document
(`cargo airbug-bench analyze --format html`, also with `--summary-scale logarithmic`), and the
experiment document (`cargo airbug-bench report … --output …html`) twice — once for a single run and
once as `report .airbug-bench/gapclose2 --baseline .airbug-bench/gapclose`, the only document that
carries the effect forest and the point-estimate bars. A baseline has to come from the same machine
state: `cache-fixed --baseline cache-demo` renders `Comparison unavailable: incompatible environments`
because the two runs differ in `kernel` (27.3.0 against 25.6.0) and `host`, and
`bench/src/analysis.rs:176` compares the environment block exactly.

- Charts render: 65 `<svg>` in the run report, 19 in each summary document, 11 in the single-run
  experiment document, 58 in the comparison document; 1 table in the first three, 2 and 12 in the last
  two; 0 `<svg>` without a `<text>` anywhere. The comparison document draws
  `Effect estimates and confidence intervals` (9 intervals), `Point estimates by metric` (9 bars),
  `Median per process` (180 cells) and the violin summary. Element screenshots of
  `Median per process` and `wall violin summary` show them drawn, not as blank boxes.
- Readability: page overflow 0 px and 0 elements clipped outside a scroller in every document and
  viewport, and 0 `<svg text>` reaching outside its own `viewBox`; 9 143 characters of text in the run
  report, 17 889 in the linear summary document, 17 942 in the logarithmic one, 4 752 in the single-run
  experiment document, 61 619 in the comparison document.
- Controls work: case search `85->76->85` (run report) and `38->2->38` (summary document) visible
  rows, details and sections. On the run report the row counter itself goes `9 / 9` → `1 / 9` →
  `9 / 9`, while its 74 chart accordions stay visible: the search filters the measurement table, not
  the document. A summary toggled, a sortable header clicked, and in-page navigation reached
  `#report-section-1` (scroll y 707 wide, 769 narrow) from the contents index, which the shipped script
  fills at runtime with 69 section and chart links (24 on the single-run experiment document, 102 on
  the comparison document). The outcome `<select>` with its 8 options (`All outcomes`, `regression`,
  `error`, `unavailable`, `inconclusive`, `uncompared`, `diagnostic`, `passed_comparison`) and the
  `#expand`/`#collapse` buttons sit in `nav#collection-tools`, which `bench/src/report-template.html:16`
  unhides only when `article[data-outcome]` exists — so they are reachable on the experiment documents
  (`cargo airbug-bench report … --output …html`) and stay hidden on the run and summary documents. On those
  experiment documents the filter is exercised too: on the single-run one `All -> 1`, `regression -> 0`, `error -> 1`,
  on the comparison one `All -> 1`, `regression -> 0`, `error -> 0`, `inconclusive -> 1` (that pair
  differs by less than the declared margin), and the row counter follows `37 / 37` → `4 / 37` →
  `37 / 37`. `#collapse` closes every `<details>`; `#expand` only opens the ones inside a visible
  `article:not([hidden])` (`bench/src/report-template.html:16`), which is why it moves 11 of the 12
  accordions on an experiment document and none on a run document that has no articles. Navigation
  between the summary and the case views was measured in both directions: from the index to
  `#report-section-4` (`Median per process`, scroll y 1988, its `<svg>` in view) and to
  `#report-section-65` (`cache-benchmark/hash-fnv1a-large …`, y 6427), and a cold load of
  `report.html#report-section-66` landed at that caption (top 20 px) with the enclosing `<details>`
  opened by the script, so a bookmark into a collapsed chart reaches the chart rather than empty space.
- No page or console errors in either viewport. Hover detail was measured separately over every
  visible mark using Chromium's own rule: a mark's tooltip is the first `<title>` on the mark **or on
  any ancestor**, and `Plot::rect` wraps each cell in `<g><title>…</title><rect/></g>`, so the text is
  not a child of the shape. Looking only for a child — as this section did until now — counted every
  heatmap cell as unlabelled; that reading was wrong and is replaced here. With the ancestor rule the
  run report holds 824 marks, 692 of them labelled (180 only through the wrapping `<g>`), and all 132
  unlabelled ones are chart chrome: one plot background and one axis frame per chart plus the heatmap's
  two legend swatches. The summary document holds 425 marks, 387 labelled, and its 38 unlabelled are the
  same backgrounds and frames. No data mark is missing a tooltip. Three heatmap cells were confirmed
  independently of the DOM walk: the pixel at a cell's centre hit-tests to the `<rect>` whose ancestor
  `<title>` is the expected label, and Chromium's accessibility tree gives that wrapping `<g>`
  `role="group"` with the same name while the `<rect>` itself is `role="none"`. The report has no custom
  tooltip layer (no tooltip element in `bench/src/report-template.html`), so hover detail is the
  browser's native `<title>` rendering, which a screenshot cannot capture. The single-run experiment
  document holds 402 marks with 378 labelled (all 180 heatmap cells labelled only through their
  wrapping `<g>`) and 24 unlabelled chrome; the comparison document holds 4 720 marks with 4 619
  labelled, 1 109 of them through an ancestor, and the same 101 backgrounds and frames. Counting bar
  rows needs care: `Plot::bar` draws a horizontal stroke, whose geometry box is 0 px tall, so a filter
  on `getBoundingClientRect()` drops them even though they paint a 16.7 px band. Measured over the
  stroke band instead, the 9 bars of `Point estimates by metric` hit-test to their own `<path>` 3 times
  out of 3, and the 9 forest intervals likewise.
- Lane labels were cut. 18 `<text>` nodes began left of their `viewBox` and are therefore not painted at
  all: 9 in the violin summary (14–76 px lost) and 9 in `Median per process` (128–178 px lost), which is
  what produced readings like `-nv1a-small / wall (ns) / candidate`. `charts::heatmap`, `charts::bars`
  and `violin::figure` now size the left gutter from their longest label (`Plot::lane_gutter`: at most 45%
  of the canvas, never below the chart's own minimum) and `Plot::lane_label`, which `Plot::bar` uses the
  same way, shortens what still does not fit **in the middle**, keeping the full text on hover. Re-measured
  on the regenerated documents: 0 `<text>` outside its canvas. In the run report 7 heatmap labels need
  elision and draw 53 of their 55–60 characters with the complete name in a `<title>`; in the comparison
  document 6 do, while the 9 bar rows (39–48 characters) now fit whole: the left margin moved from
  its old fixed 250 to the 45% cap of 324, so a 48-character label ends 1.2 px inside the canvas where it
  used to start 73 px outside it. Covered by `lane_gutter_widens_for_labels_without_losing_the_plot`,
  `lane_labels_elide_in_the_middle_and_keep_their_full_text` and
  `bar_rows_keep_long_labels_inside_the_canvas`. `charts::timeline` took the same gutter helper but no
  generated report calls it yet — only `bench/examples/viz_gallery.rs` renders it — so its behaviour is
  proven by those unit tests, not by a browser.
- Screenshots `<file>-{wide,narrow}[-full].png` — 20 of them, 16 for the run, summary and single-run
  experiment documents and 4 for the comparison document — were written to a scratch directory and are
  not committed, like the rest of the run artifacts. The harness reports the same controls on the
  comparison document: `search 54->2->54; select 8; #expand open=11; #collapse open=0; details toggled;
  sort clicked; nav #report-section-1 y=910; hover ok`, with 4 497 `<title>` elements and 211 form
  controls in its DOM. Its first attempt died on `page.screenshot: Timeout 30000ms` while capturing the
  1 MB document full-page on a loaded machine. The harness now gives a capture 120s, records a failed
  capture in that page's `errors` instead of aborting the run, and exits nonzero when any page reported
  one — verified against a read-only output directory, where both rows still carried their chart counts
  and the run exited 1 — and a call with no file arguments prints the usage line and exits 2 instead of
  reporting an empty green run. That timeout is a harness limit, not a rendering failure.

One legibility limit remains and it is a presentation policy, not a rendering failure.
`violin::figure` fits the shared x axis to the kernel support of every lane, so the `wall (ns)` figure
runs from −1 000 000 to 3 000 000 ns — the negative bound is Gaussian tail, no duration is negative —
and each body is read against that span: `soa-pattern` 542 px, `aos-pattern` 314,
`heap-alloc-scattered` 166, `hash-fnv1a-large` 33, `random-scattered` 25, and 1.8–5.4 px for
`arena-alloc-small`, `hash-crc32-small`, `hash-fnv1a-small` and `sequential-warm` on a 960-unit canvas.
The per-violin normalization covers density height only, never the axis, so those four collapse into
hairlines. The documented knob already resolves it: `Suite::summary_scale`/`summary_scale_case`, or
`--summary-scale logarithmic` on `analyze`, re-render the same nine lanes 257–471 px wide with every
shape readable. Clipping the default domain to robust percentiles would change what the figure means in
every report, so that is left to the owner. `test-report-navigation.cjs` cannot see any of this, because
it drives the shipped script through a DOM test double rather than a browser.

## Terminal acceptance of console reports — 2026-12-10

`bench/scripts/terminal-acceptance.py <out.html> <executable>` is a manual tool, not a CI gate: it runs a
built direct harness in a real PTY at 80 and 120 columns in every console mode and returns the rows it
measured plus a rendered page with the colours, so a person can look at the output instead of trusting a
diff. Measured with `target/release/examples/sort --no-history --samples 3 --warmup-ms 0 --resamples 32`:
`list-tree` fits both widths (16 characters at most); `quiet` needs 89–90 columns for one data row and
overflows at 80; `tree` rows reach 145 columns — `USABILITY.md` documents that the tree caps its
*indentation* to about a third of the width while keeping names and values complete, so those rows are
the intended tradeoff, not a regression; the summary prose is what genuinely exceeds a terminal:
outlier/classification notes reach 236 characters and 12–24 lines of it spill at 80 columns.
Wrapping report prose to the terminal width was not done here because the same note text feeds Markdown
and HTML, where the browser reflows it already, and a hard break would land in those documents too.
Adding a green CI step that encodes the current over-width counts would assert nothing, so the script stays
an eyeball tool until the wrapping decision is taken.

`bench/scripts/visual-acceptance.cjs` needs Playwright with Chromium and is run by hand for the browser
evidence above. `bench/scripts/browser-driver.cjs` is a measurement entry point (see `MEASUREMENT.md`), not
a check: it needs the same browser, and the repository has no browser job, so nothing in CI drives it.
