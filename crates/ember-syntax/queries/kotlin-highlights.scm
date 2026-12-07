; Highlights for tree-sitter-kotlin-ng, written for Ember Code (the crate
; ships no query). In this grammar `true`, `false`, `null`, `break` and
; `continue` parse as identifiers, so they are matched by text.

(line_comment) @comment
(block_comment) @comment

(string_literal) @string
(multiline_string_literal) @string
(character_literal) @string
(escape_sequence) @string.escape

(number_literal) @number
(float_literal) @number

((identifier) @constant.builtin
  (#any-of? @constant.builtin "true" "false" "null"))
((identifier) @keyword
  (#any-of? @keyword "break" "continue"))

(annotation) @attribute
(label) @label

(package_header (qualified_identifier) @namespace)
(import (qualified_identifier) @namespace)

(function_declaration name: (identifier) @function)
(call_expression (identifier) @function.call)
(call_expression (navigation_expression (identifier) @function.method .))

(class_declaration name: (identifier) @type)
(user_type (identifier) @type)

(this_expression) @variable.builtin
(super_expression) @variable.builtin

[
  "package" "import" "as" "class" "fun" "interface" "object" "val" "var"
  "typealias" "companion" "init" "constructor" "where" "by" "get" "set"
  "for" "in" "while" "do" "enum" "sealed" "annotation" "data" "inner"
  "value" "tailrec" "operator" "infix" "inline" "external" "suspend" "const"
  "public" "private" "protected" "internal" "abstract" "final" "open"
  "override" "lateinit" "vararg" "noinline" "crossinline" "expect" "actual"
  "is" "if" "else" "when" "try" "catch" "finally" "return" "throw" "out"
] @keyword
