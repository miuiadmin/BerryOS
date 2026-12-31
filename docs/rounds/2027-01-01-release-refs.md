### 方向 11 发行引用与版本字段（2027-01-01）

内部 x86 封存允许 `main` push，公开入口仍仅限相符标签。原实现把 `ref` 直接放进集合查找，数组、对象会触发 `TypeError` 而非约定的 `ValueError`；现先核字符串。`version` 字段必须是裸 `0.x.y-beta.N`，标签才加 `v`，拒绝 `refs/tags/vv…`。`tools/test-release-assets.py` 同验内部和公开两种入口，不改发行清单与历史标签。
