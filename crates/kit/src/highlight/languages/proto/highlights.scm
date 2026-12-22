[
  "edition" "enum" "extend" "extensions" "import" "map" "max" "message" "oneof" "option" "optional"
  "package" "public" "repeated" "required" "reserved" "returns" "rpc" "service" "stream" "syntax"
  "to" "weak"
] @keyword

[(type) (key_type) (message_name) (enum_name) (service_name) (message_or_enum_type)] @type
(rpc_name) @function
[(string) "\"proto2\"" "\"proto3\""] @string
(escape_sequence) @string.escape
[(int_lit) (float_lit) (field_number)] @number
[(true) (false)] @boolean
(comment) @comment
["(" ")" "[" "]" "{" "}" "<" ">" "=" "," ";"] @punctuation
