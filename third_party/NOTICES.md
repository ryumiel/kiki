# Third-party notices

The [Apache-2.0 project license](../LICENSE) covers original Kiki material
that its contributors are authorized to license. The components and assets
below retain their respective rights holders and terms.

## DCS integrations

- The [DCS-BIOS submodule](https://github.com/ryumiel/dcs-bios/tree/49de1bbe86d4a4ef68dfdc239d47a846aa94fda7)
  is a Git reference to a separately licensed GPLv3 project.
  The [F-14 patch](../scripts/dcs/f14-bios.patch) contains upstream Lua and
  three Kiki changes for a different revision. Its [license](../scripts/dcs/DCS-BIOS-LICENSE)
  and [source preparation instructions](../docs/tools/f14-bios-profile-setup.md)
  accompany the patch. Generated DCS-BIOS catalog data and the F-14 runtime
  export fixture contain material from DCS-BIOS. The runtime loads control
  definitions from a DCS-BIOS installation. Preserve upstream terms when
  redistributing the exporter or its catalog material.
- Kiki embeds [VAICOM Community Edition Lua](../scripts/vaicom-lua/README.md)
  in its patcher. VAICOM's [MIT notice](../scripts/vaicom-lua/EULA.txt)
  identifies the 2022 VAICOM Community Edition copyright. Keep this notice
  with copies, including distributions that embed the Lua. The source
  directory records the revision and local changes. Its three
  `Orig.*.lua` files reproduce DCS or terrain baselines supplied in the
  upstream archive. Rights in the underlying vendor material remain with
  its owners. The [sample exporter](../scripts/dcs-sample/VAICOMPRO/VAICOMPRO.export.lua)
  also identifies VAICOM PRO as its source.
- Use the [Heatblur F-14 manual](https://f14.manuals.heatblur.se/) for
  cockpit illustrations. Heatblur retains rights in its manual artwork.
  Earlier Kiki revisions include cockpit reference images, including images
  from Heatblur's [historical manual](https://github.com/Heatblur-Simulations/f-14-manual/tree/2789a4a5c6668553de8a04e0438462e54b589f71).
  Kiki grants no license to those images.

## Speech and audio

- The Windows [Vosk 0.3.45 distribution](https://github.com/alphacep/vosk-api/releases/tag/v0.3.45)
  provides the Vosk header, import library and runtime. Vosk uses
  [Apache-2.0](vosk-osx-universal2-0.3.44/COPYING). The [macOS Vosk
  0.3.44 binary](vosk-osx-universal2-0.3.44/README.md) comes from the
  upstream universal2 wheel.
- The Windows archive also supplies `libgcc_s_seh-1.dll` and
  `libstdc++-6.dll`. See the [GNU GPL](vosk-win64-0.3.45/COPYING.GCC)
  and the [GCC Runtime Library Exception](vosk-win64-0.3.45/COPYING.RUNTIME).
  When redistributing the runtime libraries themselves, provide access to
  their corresponding source under the applicable GPL distribution terms.
  The [winpthreads notices](vosk-win64-0.3.45/COPYING.winpthreads)
  accompany `libwinpthread-1.dll`.
- The bundled English **model weights** are `vosk-model-small-en-us-0.15`,
  Copyright 2020 Alpha Cephei Inc. Alpha Cephei lists this model under
  Apache-2.0 in its [model catalog](https://alphacephei.com/vosk/models).
  The [model README](vosk-model-small-en-us-0.15/README) retains the notice.
  Kiki includes a vocabulary list extracted from the model's graph symbols.
- The optional Rio Windows training build compiles [Sonic 0.2.0](../kiki-rio/internal/trainingcuda/sonic/README.md),
  Copyright Bill Cox, under its [Apache-2.0 license](../kiki-rio/internal/trainingcuda/sonic/COPYING).
  The separately provisioned Kokoro model, voice, tokenizer, inference engine
  and GPU runtime are identified in the [Rio setup guide](../kiki-rio/README.md).
  The pinned [b96 model card](https://huggingface.co/msgflux/Kokoro-82M-streaming-onnx/blob/31b41705192e128512e27276ee0dc1bb197a2cc1/README.md)
  and [tokenizer repository](https://huggingface.co/onnx-community/Kokoro-82M-v1.0-ONNX/blob/1939ad2a8e416c0acfeecc08a694d14ef25f2231/README.md)
  each declare Apache-2.0.
- Desktop preview recordings, sound effects and speech fixtures are audio
  assets. The [speech fixture generator](../test-data/speech-fixtures/generate_phrases.ps1)
  uses a locally installed Windows voice. Kiki's software license does not
  grant rights to third-party recordings or voice assets.

## Application assets and package dependencies

React, Tauri and Vite retain their rights in the logos included in the
desktop scaffold. Kiki's license grants no rights to third-party trademarks.
Rust, Go and npm package dependencies retain their own licenses. Consult the
upstream notices for the versions resolved by the lockfiles or Go module
graph when distributing a build. The [OpenXR layer build](../openxr-layer/CMakeLists.txt)
uses the Khronos OpenXR SDK from its upstream main branch. Keep the license and
notices associated with the SDK revision used for a given build.
