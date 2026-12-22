; After tree-sitter-javascript 0.23.1, `queries/highlights-jsx.scm` (MIT).
(jsx_opening_element (identifier) @tag (#match? @tag "^[a-z][^.]*$"))
(jsx_closing_element (identifier) @tag (#match? @tag "^[a-z][^.]*$"))
(jsx_self_closing_element (identifier) @tag (#match? @tag "^[a-z][^.]*$"))
(jsx_attribute (property_identifier) @attribute)
[(jsx_opening_element ["<" ">"] @punctuation) (jsx_closing_element ["</" ">"] @punctuation)]
(jsx_self_closing_element ["<" "/>"] @punctuation)
