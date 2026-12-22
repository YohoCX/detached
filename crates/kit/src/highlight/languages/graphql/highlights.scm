[
  "directive" "enum" "extend" "fragment" "implements" "input" "interface" "mutation" "on" "query"
  "repeatable" "scalar" "schema" "subscription" "type" "union"
] @keyword

(named_type) @type
(object_type_definition (name) @type)
(interface_type_definition (name) @type)
(union_type_definition (name) @type)
(scalar_type_definition (name) @type)
(enum_type_definition (name) @type)
(input_object_type_definition (name) @type)
(directive "@" @attribute (name) @attribute)
(variable) @variable
(enum_value) @constant
(description) @comment
(string_value) @string
[(int_value) (float_value)] @number
[(boolean_value) (null_value)] @boolean
(comment) @comment
["(" ")" "[" "]" "{" "}" "!" ":" "=" "|" "&" "..."] @punctuation
