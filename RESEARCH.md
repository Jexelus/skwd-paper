# Ryoku WP Engine — исследование текущего движка живых обоев

Дата: 2026-12-17
Машина: Ryoku (Hyprland), RTX 4070 SUPER (12 ГБ), 2 монитора: DP-1 1920×1080 (scale 2), DP-2 2560×1440 (scale 1.333).
Пакеты: `ryogami 1:1.1.0.r6233.g0bf1174-1`, `skwd-paper-bin 1.0.0_beta.29-1` (исходники `liixini/skwd-paper`, MIT, тег `v1.0.0-beta.29`).

Цель: оценить переписывание движка отображения живых обоев: (1) корректность отображения сцен,
(2) потребление VRAM/GPU, (3) правовой статус использования Steam Workshop контента (WE-сцены).

> **Статус (2026-12-17): форк создан.** Локальный форк: `~/Projects/ryoku-wp-engine`
> (ветка `ryoku`, remote `upstream` = `liixini/skwd-paper`, коммит `ab6d71d` = beta.29).
> Сборка проверена; см. раздел 0. Первое исправление (DXC) и инструмент аудита шейдеров — там же.

---

## 0. Форк, сборка и первое исправление (DXC)

- Сборка (системный Rust 1.100.1; `rust-toolchain.toml` 1.94.1 игнорируется без rustup):
  нужны Vulkan headers; без root они лежат в `~/.cache/skwd-build/Vulkan-Headers` (build.rs сам его ищет):
  ```bash
  git clone --depth 1 https://github.com/KhronosGroup/Vulkan-Headers.git ~/.cache/skwd-build/Vulkan-Headers
  cd ~/Projects/ryoku-wp-engine
  VULKAN_INCLUDE_DIR="$HOME/.cache/skwd-build/Vulkan-Headers/include" cargo build --workspace --locked
  ```
  Собираются `target/debug/skwd-paper` (в пакете ставится как `skwd-paper-v2`), `skwd-wall-vk`,
  `skwd-wall-still`. Для запуска форка параллельно системному демону есть env:
  `SKWD_PAPER_V2_SOCKET=/tmp/.../paper.sock`, `SKWD_PAPER_VK_BIN`, `SKWD_PAPER_STILL_BIN`.
- **Корень большинства ошибок шейдеров — отсутствие DXC (`libdxcompiler.so`).**
  Движок умеет два бэкенда: приоритетный HLSL→SPIR-V через DXC (`hlsl.rs`, `hassle_rs`, опционально
  `directx-shader-compiler`) и запасной самописный HLSL→GLSL + shaderc (`shader.rs`). В этом
  образе `libdxcompiler.so` нет (пакет `skwd-paper-bin` его не тянет), поэтому все эффекты идут
  через запасной путь и 19 уникальных workshop-эффектов (80 pass-компиляций из 1937 на 36 сценах)
  не собираются.
- Проверено с пакетом `directx-shader-compiler` из extra (распакован в `/tmp/opencode/dxc`, без установки):
  ```bash
  pacman -Sp directx-shader-compiler   # URL пакета
  # скачать и распаковать в /tmp/opencode/dxc → usr/lib/libdxcompiler.so
  export SKWD_DXC_PATH=/tmp/opencode/dxc/usr/lib/libdxcompiler.so
  export SKWD_WE_ASSETS=/mnt/QQOP/SteamLibrary/steamapps/common/wallpaper_engine/assets
  cargo test -p paper-scene --locked     # 1587 passed, 0 failed (без DXC: 5 failed "dxc unavailable")
  cargo run -q -p paper-scene --example effect_compile_audit -- /mnt/QQOP/SteamLibrary/steamapps/workshop/content/431960
  ```
  Результат `effect_compile_audit`:
  - `SKWD_PAPER_SHADER_BACKEND=glsl`: `scenes=36 passes=1937 failures=80`, 19 уникальных эффектов;
  - `SKWD_DXC_PATH=...`: `backend=hlsl/dxc scenes=36 passes=1937 failures=0`.
  Offscreen-захват `skwd-wall-vk --scene-thumbnail-worker` с DXC для активной сцены 3050043876:
  GLSL-лог содержит 3 `hidden effect unavailable` (`test_shader`, `sine_wave`, `chromatic_aberration`),
  с DXC — ни одного.
- Поиск DXC в коде (`crates/paper-scene/src/hlsl.rs::load_dxc`): `SKWD_DXC_PATH` → рядом с бинарником
  (`libdxcompiler.so` / `../lib/libdxcompiler.so`) → `~/.local/lib/libdxcompiler.so` → `/usr/lib`,
  `/usr/lib64`. Отключить HLSL-путь: `SKWD_PAPER_SHADER_BACKEND=glsl`.
- **Что сделать для системы:** установить `directx-shader-compiler` (extra) либо положить
  `libdxcompiler.so` в `~/.local/lib/` — движок подхватит его при следующем старте рендерера.
  В форке имеет смысл добавить это в зависимости/документацию и предупреждение при отсутствии DXC.
  **Сделано 2026-12-17:** установлен `directx-shader-compiler 1.10.2611-1` (`/usr/lib/libdxcompiler.so`);
  `effect_compile_audit` без env: `backend=hlsl/dxc scenes=36 passes=1937 failures=0`;
  `ryogami.service` перезапущен; `/usr/bin/skwd-wall-vk --scene-thumbnail-worker` для 3050043876 и
  3027298897 — 0 `hidden effect unavailable` / 0 ошибок компиляции.
- Добавлен диагностический пример `crates/paper-scene/examples/effect_compile_audit.rs`.

### 0.1 BC7-кэш текстур (реализовано)

- Новый модуль `crates/paper-scene/src/tex_cache.rs`: RGBA8 → BC7 (`texture-compressor 0.2.4`,
  `Effort::Balanced`, `encode_parallel`/rayon), все mip-уровни сохраняются. Дисковый кэш
  `~/.cache/skwd-wall/scene-textures/<sha256>.bc7` (ключ = уровни+размеры+effort+версия),
  чтение с валидацией, атомарная запись 0600, очистка LRU до 512 МиБ.
  Переключатели: `SKWD_PAPER_BC7=0` (выключить), `SKWD_PAPER_BC7_EFFORT=fast|balanced|quality`.
- Интеграция: `TextureInterner::intern_key` (`crates/paper-vk/src/app/scene.rs`) сжимает только
  `Rgba8`-текстуры (≥16 КиБ), когда `renderer.supports_bc()` и это не text-текстура; при ошибке
  откатывается на RGBA8. В лог добавлена строка `skwd-wall-vk: BC7 texture compression`.
- Замеры на `we:3050043876` (offscreen capture):
  - 10 уникальных текстур: **178.69 МиБ → 44.75 МиБ** (−133.94 МиБ);
  - `scene resources texture_bytes`: **224 750 080 → 79 106 560 Б** (−138.9 МиБ; оценка сцены
    607 → ~468 МиБ);
  - второй запуск: `cache_hits=10`, холодный первый запуск +1.5 с (capture 3.13 → 4.60 с),
    тёплый 3.09 с (на уровне несжатого);
  - качество: PSNR off vs BC7 у Black Hole 62.2 dB (maxdiff 9), верхние 650 строк активной сцены 51.5 dB
    (правый нижний угол — аудио-виджет, он меняется от живого звука).
- `Black Hole` (2610843611): 3 текстуры 138.5 → 34.6 МиБ; `texture_bytes` 146.78 → 37.32 МБ.
- Бенч `bc7_bench` (16 потоков, 178.7 МиБ): Fast 0.33 с / 47.9 dB, Balanced 1.68 с / 50.5 dB,
  Quality 1.87 с / 50.6 dB.
- Тесты: `paper-scene` 1591 passed (4 новых в `tex_cache::tests`); `skwd-wall-vk` 487 passed,
  6 падений — средовые (`disk scratch required`/sandbox, не связаны с текстурами).

### 0.2 Деплой форка на живую систему (2026-12-17)

- Собраны release-бинарники: `VULKAN_INCLUDE_DIR=~/.cache/skwd-build/Vulkan-Headers/include
  cargo build --release --locked -p skwd-paper -p skwd-wall-vk -p skwd-wall-still`.
- Установлены в `/usr/bin/` (как в пакете `skwd-paper-bin`):
  - `/usr/bin/skwd-paper-v2` ← `target/release/skwd-paper` (`9c33245b…`);
  - `/usr/bin/skwd-wall-vk` (`8ea76a65…`);
  - `/usr/bin/skwd-wall-still` (`327936e2…`).
- Бэкап оригиналов: `~/.local/share/ryoku-wp-engine/original-bin/` (+ `SHA256SUMS`).
- Для применения остановлены `ryogami.service`, старый `skwd-paper-v2` (PID 3955) и рендерер,
  затем сервис запущен заново. Сейчас живут новые PID: ryogami 127798, paper 127840, vk 127849.
- Проверка на живых обоях `2101561987` (ASCENSION): в `~/.cache/ryogami/paper.log`:
  `BC7 texture compression textures=27 cache_hits=1 raw_mib=111.34 encoded_mib=27.87 saved_mib=83.47`,
  `scene resources ... texture_bytes=38904352` (было ~126.6 МБ), `first scene frame committed`,
  0 `hidden effect unavailable` на новом рендерере; `nvidia-smi` у `skwd-wall-vk` 299 МиБ.
- **Откат:** скопировать файлы из `~/.local/share/ryoku-wp-engine/original-bin/` обратно в `/usr/bin/`
  (`sudo install -m 0755 ...`), остановить `ryogami.service` + `pkill -x skwd-paper-v2` +
  `pkill -x skwd-wall-vk`, запустить `systemctl --user start ryogami.service`.
- **Важно:** бинарники принадлежат пакету `skwd-paper-bin`; `ryoku update`/`pacman -Syu` может
  перезаписать их оригиналом. Чтобы закрепить форк, позже нужен свой пакет (или `paths.paperBin`
  на пользовательскую сборку).

### 0.3 Фикс «шейдерной» ошибки на ASCENSION (на самом деле масштаб слоя)

- Симптом: обои `2101561987` (ASCENSION) показывали крупные размытые блоки вместо чёткого коллажа.
  В логах при этом **не было** `hidden effect unavailable`/ошибок компиляции — DXC и BC7 ни при чём
  (баг воспроизводился на оригинальном бинарнике с `SKWD_PAPER_SHADER_BACKEND=glsl` и `SKWD_PAPER_BC7=0`).
- Причина: слой `200` «Color Spiral» — простая картинка 256×256, растянутая `scale=35` до 8960×8960;
  его эффект `colorblend` семплит сцену под слоем (`SceneUnderLayer`/crop). `image_effect_dimensions`
  брала **нативную текстуру** (256×256) как размер effect-workspace, поэтому сцена под слоем
  рисовалась в 256×256 и растягивалась на весь экран. (В WE слой эффектов масштабируется по
  отображаемому размеру.)
- Исправление:
  - `layer_effect_dimensions`: для простых source-image слоёв берётся `max(нативный размер,
    отображаемый footprint в пикселях raster)`;
  - `clip_upscaled_layers` (в `build_group`): увеличенные простые image-слои (без spatial/geometry
    со смещением/поворота, материалов, атласов, ссылок из других effect-слоёв) обрезаются по
    видимой области canvas; UV-поддиапазон передаётся в `FxBuilder` как base UV и в fallback-quad,
    геометрия пересчитывается на видимый прямоугольник. Это не даёт effect-workspace раздуться до
    8192² и держит его в разрешении raster (для ASCENSION — 4096×1152 в живом рендере).
  - Тесты: обновлён `dynamic_source_extent` (64×64 вместо 32×32), добавлен
    `oversized_upscaled_image_clips_effect_workspace_to_canvas`.
- Проверка: offscreen-capture ASCENSION теперь чёткий (совпадает с композицией без `colorblend`,
  видны панели, часы, текст и цветовой тинт); live-лог: `pool_mib=169.44` (было 142 у сломанного
  варианта; +27 МиБ — три полноразмерных таргета 4096×1152 для `colorblend`), `texture_bytes=38904352`,
  BC7 `27/27 cache_hits`, `nvidia-smi` 326 МиБ. Release переустановлен в `/usr/bin/` и сервис перезапущен
  (PID ryogami 142882, paper 142928, vk 142937).

### 0.4 Производительность: кэш текста, SceneScript и асинхронная отправка кадра

Профилирование сцены `2902406982` (139 слоёв, 57 цепочек эффектов, 2560×1440 raster) показало,
что при 144 fps CPU-часть кадра была больше GPU-работы (~3.2 мс/кадр по GPU-таймстампам):

- **Текст перерисовывался каждый кадр.** У объектов `437`/`3423` («Now playing ...») свойство
  `maxwidth` анимировано (`730..888`, 60 кадров, loop), поэтому `ScriptText::update_style`
  менял `style_revision` каждый кадр и запускал `create_text_texture` с блокирующей загрузкой
  `3.2–3.3 мс/кадр` (`text_upload`), хотя пиксели и layout не менялись. Добавлен
  `style_revision` в `ScriptText`, кэш текстур (до 96 записей) и хэш-фингерпринт
  растеризованных пикселей/layout: при совпадении текстура и загрузка переиспользуются
  (`text_upload` → ~0.3–0.5 мс/кадр, `scr_text` 4.3–5.7 → ~1.2–1.5 мс/кадр).
- **SceneScript tick.** 175 `export function update` вызываются каждый кадр; добавлен
  специализированный `__invokeUpdate` (без строкового диспетчера), кэш `state`/`shaderConstant`/
  `update` в модулях, отслеживание `readonly`-дескрипторов (без `getOwnPropertyDescriptor` на
  каждом обращении), быстрые чтение/запись `Vec2/3/4` и `__plain` строк; `scr_tick` ~1.4–2.0 мс/кадр,
  все тесты `paper-scene` (1591) проходят.
- **Асинхронная отправка сцены.** `submit_scene_batch_async` завершает command buffer и
  отправляет его без `wait_render`; ожидание перенесено в `wait_render` после CPU-фазы скриптов
  (`advance_scripts`) и перед изменением GPU-ресурсов/началом следующего батча. Текстовые
  загрузки/удаления кэша, видео и image-samples при необходимости ждут fence; предусмотрен
  аварийный `SKWD_VK_SYNC_SUBMIT=1`. Это перекрывает CPU-скрипты (~3–4 мс) с GPU предыдущего
  кадра (~3.2–4.5 мс).
- **Замеры `SKWD_VK_SCENE_BENCH=120`** после чистки профилировщика: было ~11.95 мс/кадр,
  синхронная отправка 7.2–7.3 мс/кадр, асинхронная 4.45 мс/кадр (~225 fps в offscreen-bench).
- Собраны и установлены release-бинарники форка в `/usr/bin/`; живой рендерер
  `2902406982` запущен (PID `skwd-wall-vk` 235052, `skwd-paper-v2` 234977), логи без ошибок,
  `first scene frame committed on 2 output(s)`, VRAM `skwd-wall-vk` ~970 МиБ (presentation pool
  расширен до 3 буферов, 45 МиБ).

### 0.5 Живой Wayland-контур: перекрытие CPU/GPU и точный pacing (144 fps)

После асинхронной отправки сцены живой рендерер (Wayland-путь `run_scene`, не `stream_scene`)
всё ещё ждал копию кадра в презентере сразу после `compose`. Дополнительно замер показал, что
при цели 144 fps (`SKWD_PAPER_WE_FPS=144` из `ryogami.json`) цикл на деле шёл ~7.6–8.3 мс
(120–132 fps): `Target::dispatch_until` считал таймаут `as_millis()` и передавал
`timeout_ms.max(1)` в `poll`, из-за чего остаток кадра <1 мс округлялся вверх до 1 мс и каждый
кадр терял ~0.5–1 мс.

- `wayland/target.rs`: `dispatch_until` теперь использует `poll` с целыми миллисекундами, а
  остаток <1 мс добивает `sleep` с точностью до долей мс (не более 500 мкс за итерацию);
  `next_frame` в живом цикле планируется от предыдущего дедлайна (`scheduled = next_frame +
  frame_gap`), чтобы постоянные накладные расходы не сдвигали фазу.
- `Group::compose` разделён на `advance` (CPU-симуляция скриптов/частиц/аудио, загрузки текстур)
  и `render` (запись и отправка GPU-батча). В живом цикле `advance` следующего кадра
  выполняется в презентационном цикле сразу после `presenter.present`, пока GPU ещё рисует
  текущий кадр и копию в экспорт; затем `wait_render` и Wayland-commit. Для пауз, смены сцены,
  ресайза, transition, freeze и `SKWD_VK_SYNC_PRESENT=1` заранее подготовленный кадр
  сбрасывается/отключается, сохраняется поведение синхронного пути.
- Живые замеры (временная телеметрия, удалена перед коммитом): до правок 131–132 fps
  (compose ~4.0 мс, ожидание презентера 2.1 мс); после точного pacing без pipeline 142–143 fps;
  с pipeline стабильно 143.7–144.2 fps, интервал кадров 6.95 мс (цель 6.94 мс), ожидание
  презентера 0.03–0.05 мс, CPU-работа кадра (`render` + `advance`) ~4.5 мс.
- `stream_scene` (`--video-stream --scene`) не менялся — там остаётся прежний синхронный путь.
- Итоговый release установлен в `/usr/bin/skwd-wall-vk`; живой процесс PID 269812 (`skwd-paper-v2` 269744), лог без ошибок, `first scene frame committed on 2 output(s)`, VRAM 969 МиБ.

---

## 1. Как устроено сейчас

```
ryogami.service (systemd --user, PID 11407)
  сокет /run/user/1000/ryogami.sock  ← → Quickshell (оболочка, пикер Super+W /usr/share/ryogami/shell.qml)
  конфиг ~/.config/ryoku/ryogami.json
  └─ skwd-paper-v2 serve (PID 3955, сокет /run/user/1000/skwd-paper-v2/paper.sock)
       ├─ skwd-wall-still   — статика, wl_shm, без GPU (~0 VRAM)
       └─ skwd-wall-vk      — видео и WE-сцены, Vulkan, DMA-BUF в wlr-layer-shell (background)
```

- `ryogami` (Go) — каталог/индекс обоев (`~/.cache/ryogami/wallpaper/index.json`, 111 записей),
  выбор, темы/палитра, расписание, Steam Workshop, выбор рендерера.
- `skwd-paper-v2` (Rust, MIT) — менеджер раскладки по выходам; рендерер на назначение.
  Протокол JSON-RPC по Unix-сокету: `apply`, `stop`, `pause`, `resume`, `audio`, `status`,
  `outputs`, `capabilities`, `transitions`, `capture-scenes`.
- `skwd-wall-vk` — Vulkan-рендерер `video`/`we`. Для сцены на двух мониторах одна общая
  композиция `shared_composition=true` (2560×1440 по большему выходу), 2 DMA-BUF экспорта,
  без CPU readback. 30 fps cap (`weRender.fps`), опция `disableParticles`.
- Ручки Ryoku: `weRender.fps`, `weRender.disableParticles`, `weRender.scaling`, `weRender.clampSteam`,
  `paper.performanceMode` (2048 px + 30 fps для сцен), `performance.gpuDevice`,
  `playback.*`, `wallpaper.video_*`.
- Конфиг рендерера прокидывается env-переменными (`SKWD_WE_ASSETS`, `SKWD_PAPER_WE_FPS`,
  `SKWD_PAPER_WE_DISABLE_PARTICLES`, `SKWD_VK_DEVICE`, `SKWD_VK_SCENE_CLAMP`, `SKWD_VK_SCENE_STRICT` и т.д.).

Заявленные самим движком возможности (`paper-control/src/protocol.rs`, `capabilities`):
- supported: `image-layers`, `effect-chains`, `cross-layer-render-targets`, `particles`,
  `puppet-skeletons`, `scene-audio-mixing`, `user-properties`;
- partial: `shader-dialect`, `particle-timing-density-trails`, `particle-refraction`;
- unsupported: `embedded-video-textures`, `animated-image-textures`, `audio-reactivity`,
  `event-driven-sounds`, `light-objects`, `text-objects`;
- типы проектов: `scene`, `video`; отклоняются `web`, `application`.

---

## 2. Корректность: что не отображается / отображается не так

### 2.1 Аудит библиотеки Workshop (47 элементов: 36 сцен, 6 видео, 3 web, 2 без project.json)

Собран `scene_audit` из `liixini/skwd-paper` (ветка на коммите `ab6d71d6`, = beta.29):

- разобрано сцен: **36/36**;
- **без известных native-пробелов: только 9 из 36 (25%)**;
- `audio-reactive`: **23 сцены (63%)**;
- `text-objects`: **19 сцен (52%), 313 объектов**;
- `texture-parse-failures`: 1 сцена (2150461954 «black hole»: `materials/background.tex` 570 425 344 Б > лимита 536 870 912 Б);
- incidence: effects=32, particles=23, puppet=4, audio=23, scripts=25, parallax=11,
  sound-objects=15, gif-tex=9, video-tex=3;
- Web-обои (3 шт.: The Matrix Rain, Colorful Fluid Animation, Black Hole Simulation) движком
  принципиально не поддерживаются и даже не попадают в индекс `ryogami`.

### 2.2 Ошибки компиляции шейдеров (реальные запуски, `~/.cache/skwd-wall-v2/skwd-wall-vk.log`)

Кастомные effect-шейдеры воркшопа компилируются через собственный транслятор HLSL→GLSL + shaderc
и падают на типах/перегрузках. На этой машине не скомпилировались **12 различных эффектов**:

| Эффект | Ошибок | Где проявился |
|---|---:|---|
| `workshop/2800594362/effects/clipping_mask` | 11 | 3039882306 |
| `workshop/2276133857/effects/better_blend` | 3 | 2420131394 |
| `workshop/2423877731/effects/chromatic_aberration` | 2 | активная 3050043876 и ещё 5 сцен |
| `workshop/2532085115/effects/old_film` | 1 | 3027298897 |
| `workshop/2138904733/effects/cutout_vignette` | 2 | 3027298897 |
| `workshop/2077624697/effects/vhstest` | 3 | 2210521967 |
| `workshop/2342779250/effects/test_shader` | 1 | активная 3050043876 |
| `workshop/2402621362/effects/sine_wave` | 3 | активная 3050043876 |
| `workshop/2822917890/effects/blur_gaussian` | 1 | 3027298897 |
| `workshop/2084198056/effects/Simple_Audio_Bars` | 5 | 2420131394 |
| `workshop/2795521260/effects/color_grading` | 2 | 2795521260-сцены |
| `workshop/2811235087/effects/lens_distorsion` | — | — |

Полный прогон `effect_compile_audit` по всем 36 сценам (1937 pass-компиляций): запасной GLSL-путь
даёт **80 ошибок компиляции у 19 уникальных эффектов**; приоритетный HLSL-путь через DXC — **0 ошибок**
(см. раздел 0). В реальных логах до этого успели проявиться 12 из них.

На активной сцене `we:3050043876` (麻匪 蓝火女孩) запасной путь отключает 3 эффекта:
аудио-слой (2 эффекта) и общий фильтр `chromatic_aberration`. Ошибки вида
`cannot convert from ' temp highp 2-component vector of float' to ' temp highp float'` —
это ошибки сгенерированного GLSL (shaderc), т.е. баги запасного транслятора HLSL/GLSL-диалекта;
при наличии DXC они исчезают.

### 2.3 SceneScript

`script_audit` по 25 сценам со скриптами: **4 сцены с ошибками выполнения** (QuickJS):
- 2915100475 (media visualizer + clock): `SceneScript dynamic image creation requires resources`;
- 3223077541 (Circular Black Hole): `cannot read property 'stop' of undefined` (4 ошибки);
- 3047405322 (SandBlack): 4 ошибки;
- 2992803622 (Music Player): 5 ошибок.

Плюс у 3223077541 при загрузке `skipped 2` слоя.

### 2.4 Прочие заявленные пробелы

- `audio-reactivity` официально unsupported, хотя `paper-audio` умеет снимать спектр PulseAudio (видно
  в логе `audio capture on pulse monitor`); в `validate_native_compatibility` любая audio-сцена
  получает `fidelity gap code="audio-reactive"`.
- `text-objects` нет (есть `paper-text`/`live_text` для динамического текста, но текстовые объекты сцен
  не покрыты).
- `embedded-video-textures`, `animated-image-textures` помечены unsupported (при этом в логах
  `animated image layers 1` для gifscene — покрытие частичное).
- `event-driven-sounds`, `light-objects` — нет.

---

## 3. Ресурсы: замеры и куда уходит VRAM

Активная сцена `we:3050043876`: `scene.pkg` 46 МБ, холст 3840×2160, 13 слоёв, 9 effect chain
(8 динамических), 12 систем частиц, `canvas 3840x2160 rasterized at 2560x1440`, 30 fps,
`shared_composition=true`.
`nvidia-smi`: **607 МиБ** у `skwd-wall-vk` (PID 12034), RSS 170 МБ, 13 потоков; всего на GPU занято
~1878 МиБ из 12 282. GPU utilization в момент замера 41% (включая браузер).

Разбор по `~/.cache/ryogami/paper.log`:

| Статья | Активная сцена |
|---|---:|
| Текстуры сцены (48 слотов) | 214 МиБ (224 750 080 Б) |
| Пул render-target'ов эффектов (22 цели) | 321 МиБ (336 592 896 Б) |
| Shadow-таргеты (1) | 15 МиБ |
| Presentation/swapchain/Vulkan оверхед | ~57 МиБ (остаток до 607) |
| **Итого** | **607 МиБ** |

Сумма залогированных пулов (tex+pool+shadow) по замерам из лога для разных обоев (МиБ):

| ID | Название | Canvas | Слоёв | Tex | Pool | Sh | Сумма | Пробелы / скрытые эффекты |
|---|---|---|---:|---:|---:|---:|---:|---|
| 2902406982 | 麻匪 月半与鬼哭 | 3840×2160 | 139 | 290 | 438 | 15 | 742 | audio, text; chromatic_aberration |
| 3050043876 | 麻匪 蓝火女孩 (активная) | 3840×2160 | 13 | 214 | 321 | 15 | 550 | audio; chromatic_aberration, sine_wave, test_shader |
| 3027298897 | Windows 11 with Media integration | 3840×2160 | 134 | 256 | 121 | 15 | 392 | audio, text; 4 эффекта |
| 3039882306 | 麻匪 音频识别 抽签 Media Player | 3440×1440 | 45 | 123 | 198 | 20 | 341 | audio, text; clipping_mask |
| 2101561987 | ASCENSION | 3840×1080 | 30 | 121 | 142 | 36 | 299 | audio, text (высвобождено 256 МиБ transient) |
| 3047405322 / 3091247444 | SandBlack / OLED Black | 3840×2160 | 40 | 191 | 47 | 30 | 268 | audio, text |
| 2420131394 | Aesthetic Caesar Julius | 2560×1440 | 18 | 70 | 157 | 30 | 257 | audio, text; Simple_Audio_Bars, better_blend |
| 3223077541 | Circular Black Hole | 3840×2160 | 35 (skip 2) | 80 | 123 | 15 | 219 | text + ошибки скрипта |
| 2488408736 | Girl under Rain | 3840×2160 | 4 | 100 | 82 | 30 | 212 | text |
| 3561952023 | 麻匪 快捷启动 | 3840×2160 | 110 | 75 | 114 | 15 | 204 | audio, text |
| 2610843611 | Black Hole | 1920×1080 | 3 | 140 | 0 | 0 | 140 | — (140 МиБ только текстур при 3 слоях) |
| 2210521967 | Neon Cyber Skeleton | 2800×1400 | 16 | 105 | 12 | 0 | 117 | audio, text; vhstest |
| 852380003 | Cyberpunk Rain (gifscene) | 1920×1080 | 1 | 112 | 0 | 0 | 112 | — |
| 2731897451 | Solo Leveling | 1920×1080 | 1 | 28 | 22 | 15 | 65 | — |
| 1834195089 | Samurai in the sunshine | 1920×1080 | 1 | 25 | 22 | 0 | 46 | — |
| 3849355285 | Waves | 3840×2160 | 2 | 44 | 0 | 0 | 44 | — |
| 2915100475 | media visualizer + clock | 1920×1080 | 72 | 20 | 0 | 0 | 20 | audio, text; ошибки скрипта |
| 2150461954 | black hole | 1920×1200 | 1 | 9 | 0 | 0 | 9 | texture-parse-failure (tex 570 МБ) |

Выводы:
- Движок уже не «наивный»: один Vulkan-процесс на все выходы, общая композиция, DMA-BUF без
  readback, дедупликация текстур (в активной сцене 20 текстур переиспользованы), пул целей
  переиспользуется, статичные сцены замораживаются, часть эффектов запекается/освобождается
  (ASCENSION: 398→142 МиБ).
- Основное потребление — **не оверхед, а сами ассеты сцены**:
  - текстуры грузятся как RGBA8888 (нестисненные) без GPU-сжатия; 48 слотов = 214 МиБ;
    «Black Hole» 2610843611 — 140 МиБ текстур на 3 слоя; gifscene — 112 МиБ на 1 слой;
  - пул промежуточных целей эффектов — до 438 МиБ; 22 цели для 9 цепочек эффектов
    удерживаются одновременно (снимки/зависимости/история).
- `paper.performanceMode` (2048 px) должен резать пул целей примерно на 36% (площадь 2048²/2560² = 0.64),
  но не трогает текстуры.

---

## 4. Что оптимизировать (оценки)

1. **GPU-сжатие текстур / кэш**: RGBA8 → BC7 (8 бит/пиксель, 1/4 памяти) или BC1 (1/8) где качество
   позволяет; для активной сцены 214 → ~54 МиБ (BC7), экономия ~160 МиБ. Движок уже умеет BC1/2/3/7
   (`PixelFormat::Bc7`, `create_scene_texture_pixels`), но исходные .tex почти все RGBA8888
   (аудит: 34 сцены rgba8888) и транскодирования нет. Кэш сжатых сцен на диске по хэшу scene.pkg.
2. **Downscale / мипы / ленивая загрузка**: не держать 4K-текстуры, если итоговый canvas 2560×1440;
   генерировать мип-цепочки (частично есть `MipSampling`), подгружать текстуры только видимых слоёв,
   выгружать невидимые. Экономия на 4K-текстурах ~2.25× по пикселям.
3. **Frame graph / aliasing**: переиспользовать память целей между слоями по времени жизни
   (liveness), а не только одноимённые классы в пуле; suballocation из общих блоков; снизить 22
   одновременные цели до реально живых. Потенциал — десятки–сотни МиБ на тяжёлых сценах.
4. **Понижение разрешения эффектов**: blur/bloom/glow/godrays/gaussian считать в 1/2 или 1/4
   разрешении (как делает WE в downsample-цепочках); рендер сцены в 1080p/2048p с апскейлом:
   пул 321 → ~180 МиБ (при 1080p) или ~205 МиБ (2048p), экономия ~115–140 МиБ.
5. **Форматы целей**: не использовать RGBA16F по умолчанию там, где хватает RGBA8 (в текущем коде
   fallback `R16G16B16A16_SFLOAT`), для HDR — R11G11B10F/RGBA16F только нужные проходы.
6. **Static/dynamic split**: пре-композитить статичные слои и статичные участки цепочек; не
   перерисовывать неизменившиеся слои; dirty-rect/тайлы; пропуск кадров, если сцена не меняется.
7. **CPU/загрузка**: пик RSS при загрузке из-за декодированных буферов (~204 МиБ transient в логе);
   декодировать и загружать текстуры по одной/стримингом, кэшировать BC-текстуры и SPIR-V/pipeline
   cache на диске (сейчас пересборка эффектов и пайплайнов на каждом старте).
8. **Реалистичная цель**: активная сцена 607 МиБ → ~270–300 МиБ (BC7 ~55 + цели 150–205 + presentation
   ~57) без заметной потери качества; тяжёлая 2902406982 742 МиБ → ~350–400 МиБ. Для видео-обоев
   и статики бюджеты уже сильно ниже; отдельно проверить видео-путь (VAAPI/FFmpeg → Vulkan).

---

## 5. Правовой аспект (не юридическая консультация)

### Источники
- Steam Subscriber Agreement: <https://store.steampowered.com/subscriber_agreement/>
  - §1.A: лицензия на «personal, non-commercial use», прекращается при расторжении соглашения/подписки;
  - §1.F: все права на Content and Services принадлежат Valve и/или её лицензиарам;
  - §1.G: запрещено без письменного согласия Valve копировать, распространять, переводить,
    **reverse engineer**, создавать производные работы, модифицировать и т.д.;
  - §6.B: Workshop Contributions являются «Subscriptions»; получатель имеет те же права и ограничения;
    применимы App-Specific Terms; удаление из Workshop не затрагивает уже полученные копии.
- Wallpaper Engine Workshop Addendum (`store.steampowered.com/eula/431960_eula_0`) — App-Specific Terms:
  разрешает подписчикам экспортировать/переносить контент на **совместимые мобильные устройства**
  для отображения обоев и модифицировать/оптимизировать его на системе конечного пользователя
  для технической совместимости с такими мобильными устройствами. Про Linux/сторонние desktop-рендереры
  там ничего нет.
- App details Steam API: Wallpaper Engine — Windows-only (`platforms: {windows: true, mac: false, linux: false}`),
  copyright © 2016–2026 Skutta Software GmbH.
- Исходники: `liixini/skwd-paper` — MIT (v1.0.0-beta.29), `liixini/skwd-wall` — MIT;
  `Almamu/linux-wallpaperengine` — GPL-3.0; `notscuffed/repkg` — MIT (формат PKG/TEX).

### Что это значит на практике
- **Локальное использование своих купленных обоев** (свой аккаунт Steam с приобретённым Wallpaper Engine,
  свои подписки Workshop, свой `assets` от установленной игры) — то, что делают linux-wallpaperengine,
  skwd-paper и др. Публичных прецедентов запрета нет; но с точки зрения строгого текста SSA это
  «серая зона»: §1.G формально запрещает reverse engineering и производные работы, а Addendum
  говорит только про мобильные устройства. Open-source рендереры существуют открыто, но это
  терпимость, а не явное разрешение.
- **Распространять/бандлить нельзя**: ни `assets` Wallpaper Engine (шейдеры/материалы/партиклы/пресеты),
  ни сцены/видео/превью из Workshop, ни кэши/производные от них. Текущий `skwd-paper` не кладёт их в пакет,
  а читает `SKWD_WE_ASSETS` из установленной у пользователя игры — это правильная схема с точки зрения
  минимизации риска (но пользователь обязан владеть WE; без его assets сцены не заработают).
- **Скачивание Workshop-контента**: требует Steam-аккаунт, владеющий приложением 431960 (проверка
  прав Steam/SteamCMD). Интеграция «притвориться Wallpaper Engine в Steam-клиенте» — рискованно
  с точки зрения SSA (эмуляция/подмена приложения, доступ к внутренним протоколам), в Ryoku это
  повторять не стоит; лучше полагаться на штатные подписки Steam или SteamCMD под аккаунтом-владельцем.
- **Свой движок** (Ryoku WP Engine): код можно писать с нуля или форкнуть MIT-`skwd-paper` (с атрибуцией).
  Не копировать исходники GPL-проектов в код под другой лицензией (GPL-3.0/AGPL требуют copyleft для
  производных) — их можно изучать/использовать как отдельные процессы только если это допускает
  лицензия и архитектура.
- **Рекомендуемая схема**:
  1. Собственный license-clean движок и собственный формат сцен + эффекты (или открытые CC0/CC-BY ассеты).
  2. WE-совместимость — опциональный локальный модуль: парсер scene.pkg/tex (clean-room по
     документации/наблюдению, не копируя код и ассеты WE), свои реализации встроенных шейдеров/эффектов;
     для сцен, ссылающихся на `assets/` WE, — только чтение установленных пользователем файлов
     с явным требованием «у вас должна быть лицензия Wallpaper Engine»; никаких ассетов в репозитории/пакете.
  3. Не включать Workshop-сцены/превью в поставку Ryoku, не делать публичный обмен ими; каждый
     авторский item может иметь свои условия и сторонние права (музыка, арт).
  4. В описании писать «совместимость со сценами Wallpaper Engine», не использовать бренд как свой.

---

## 6. Предварительная архитектура нового движка (варианты)

- **Язык**: Rust (как skwd-paper/skwd-wall), Vulkan (ash) или wgpu. Плюс Rust: готовый MIT-код
  `skwd-paper` как референс/база; минус — сложность Vulkan-экспорта DMA-BUF на разных драйверах
  (NVIDIA/AMD/Intel) уже решена в skwd-paper.
- **Слои**:
  1. supervisor/daemon (`serve`, Unix-сокет; совместимый с `skwd-paper-v2` JSON-RPC, чтобы
     `ryogami` можно было подключить без переписывания, или новый протокол + правки ryogami);
  2. рендерер Vulkan: scene graph (слои, эффекты, партиклы, puppet, текст, SceneScript),
     frame graph с transient-алиасингом, GPU-текстурный кэш (BC7), видео (VAAPI/FFmpeg→dmabuf),
     статика (wl_shm);
  3. шейдерный пайплайн: HLSL→SPIR-V через зрелый компилятор (DXC/glslang) вместо самописного
     транслятора; кэш пайплайнов; regression-корпус из 36 сцен пользователя;
  4. интеграция с Ryoku: `ryogami` (Go) остаётся владельцем каталога/выбора/темы; конфиг
     `weRender.*`/`performance.*`; GUI-ручки в пикере Super+W.
- **Этапы**:
  1. зафиксировать корпус (36 сцен + 6 видео + 3 web) и baseline-метрики (VRAM, GPU%, fps, ошибки);
  2. MVP: Vulkan-рендерер сцены с нормальным HLSL-компилятором, текстовым/аудио-слоями и BC7-кэшем;
  3. frame graph/aliasing, low-res эффекты, динамическое разрешение, лимит VRAM;
  4. видео-путь и web-обои (если нужны; web = отдельный процесс/браузерный слой);
  5. упаковка/лицензии: MIT-код, без WE-ассетов, опциональный локальный WE-модуль.

---

## 7. Воспроизводимость аудита

```bash
cd ~/Projects/ryoku-wp-engine
export SKWD_WE_ASSETS=/mnt/QQOP/SteamLibrary/steamapps/common/wallpaper_engine/assets
export VULKAN_INCLUDE_DIR="$HOME/.cache/skwd-build/Vulkan-Headers/include"
cargo build -p paper-scene --examples --locked
./target/debug/examples/scene_audit /mnt/QQOP/SteamLibrary/steamapps/workshop/content/431960 --markdown
./target/debug/examples/script_audit /mnt/QQOP/SteamLibrary/steamapps/workshop/content/431960
./target/debug/examples/effect_compile_audit /mnt/QQOP/SteamLibrary/steamapps/workshop/content/431960
# с DXC: SKWD_DXC_PATH=/tmp/opencode/dxc/usr/lib/libdxcompiler.so (или установленный пакет)
```

Логи: `~/.cache/skwd-wall-v2/skwd-wall-vk.log`, `~/.cache/ryogami/paper.log`.
Конфиг: `~/.config/ryoku/ryogami.json`, `~/.config/ryoku/performance.json`.
