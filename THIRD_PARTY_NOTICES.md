# Third party notices

Tonearm itself is under the GNU General Public License, version 3 (see
`LICENSE`). It includes the following, under their own licences.

## Beat This!

Tonearm finds where each bar of a song starts with the Beat This! beat and
downbeat tracker, so that two songs can be mixed beat 1 on beat 1. The model
in `assets/models/beat_this_q8.onnx` is the official `final0` checkpoint,
exported to ONNX with the matrix multiplications quantized to 8 bits.

- Foscarin, Schlüter and Widmer, "Beat This! Accurate beat tracking without
  DBN postprocessing", ISMIR 2024.
- <https://github.com/CPJKU/beat_this>

```
MIT License

Copyright (c) 2024 Institute of Computational Perception, JKU Linz, Austria

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Spleeter

The Singing slider finds a song's voice with the vocals model of Deezer's
Spleeter (2 stems), as converted to ONNX by the sherpa-onnx project. Tonearm
downloads it the first time it is needed.

- Hennequin, Khlif, Voituret and Moussallam, "Spleeter: a fast and efficient
  music source separation tool with pre-trained models", JOSS 2020.
- <https://github.com/deezer/spleeter>
- <https://github.com/k2-fsa/sherpa-onnx>

```
MIT License

Copyright (c) 2019-present, Deezer SA.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## ONNX Runtime

The models run on Microsoft's ONNX Runtime, linked into Tonearm for Windows
and carried by the Android app, through the `ort` crate (MIT or Apache-2.0).

- <https://github.com/microsoft/onnxruntime>

```
MIT License

Copyright (c) Microsoft Corporation

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Poly Haven

The skies behind Home (`assets/sky`) are made from photographed skies by Poly
Haven's artists: Kloppenheim 02, Qwantani Dusk 2, Rustig Koppie, Kloofendal
48d Partly Cloudy, Industrial Sunset 02 and Belfast Sunset. They are in the
public domain (CC0 1.0). The hills, trees and moon are Tonearm's own.

- <https://polyhaven.com/license>
