; Hefest's highlights for tree-sitter-kotlin-ng (the crate ships no query).

[
  "abstract" "actual" "annotation" "as" "by" "catch" "class" "companion" "const"
  "constructor" "crossinline" "data" "do" "else" "enum" "expect" "external" "final"
  "finally" "for" "fun" "get" "if" "import" "in" "infix" "init" "inline" "inner"
  "interface" "internal" "is" "lateinit" "noinline" "object" "open" "operator" "out"
  "override" "package" "private" "protected" "public" "return" "sealed" "set" "suspend"
  "tailrec" "throw" "try" "typealias" "val" "value" "var" "vararg" "when" "where" "while"
] @keyword

[(line_comment) (block_comment)] @comment
(shebang) @comment

[(string_literal) (multiline_string_literal)] @string
(character_literal) @string
(escape_sequence) @string.escape
(interpolation) @punctuation.special

[(number_literal) (float_literal)] @number

(this_expression) @variable.builtin
(super_expression) @variable.builtin

(function_declaration name: (identifier) @function)
(call_expression (identifier) @function.call)
(call_expression (navigation_expression (identifier) @function.method.call .))

(class_declaration name: (identifier) @type)
(object_declaration name: (identifier) @type)
(user_type (identifier) @type)
(type_alias (identifier) @type)

(annotation) @attribute
(package_header (qualified_identifier) @module)
(import (qualified_identifier) @module)
(label) @label

(parameter (identifier) @variable.parameter)
(navigation_expression (identifier) @property)
