---
"tauri-utils": patch:bug
---

Avoid panicking when converting non-finite `acl::Value` floats (`inf`, `-inf`, `NaN`) to `serde_json::Value`; they now convert to `serde_json::Value::Null`.
