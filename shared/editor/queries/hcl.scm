; Hefest's highlights for tree-sitter-hcl (Terraform and friends; the crate ships no query).

["if" "else" "endif" "for" "endfor" "in"] @keyword
(comment) @comment
[(string_lit) (quoted_template) (heredoc_template)] @string
(template_interpolation) @punctuation.special
(numeric_lit) @number
(bool_lit) @boolean
(null_lit) @constant.builtin
(block (identifier) @type)
(attribute (identifier) @property)
(object_elem key: (expression) @property)
(function_call (identifier) @function)
(get_attr (identifier) @property)
["(" ")" "[" "]" "{" "}"] @punctuation.bracket
