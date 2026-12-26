[app]
id = "{app_id}"
version = "0.1.0"
entry = "bin/{slug}"
type = "app"
intent = "interactive"

[compat]
min = "0.1.0"
target = "0.1.0"
compile = "0.1.0"

[capabilities]
console = true

[runtime]
stack_pages = 8

[ui]
label = "{app_id}"
views = "views/main.bui"
