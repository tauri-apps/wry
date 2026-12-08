---
"wry": patch
---

On macOS and iOS, avoid panicking or throwing Objective-C exceptions when serializing `evaluate_script_with_callback` results to JSON (for example, strings containing unpaired UTF-16 surrogates, `NaN`, `Infinity`, or `Date` values).
