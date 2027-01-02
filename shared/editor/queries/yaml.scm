; YAML. The first pattern that fits a place counts.

; `<<: *defaults` takes in what another mapping has.
(block_mapping_pair
  key: (flow_node
    (plain_scalar
      (string_scalar) @keyword))
  (#eq? @keyword "<<"))

; Keys, whatever they are.
(block_mapping_pair
  key: (flow_node
    [
      (double_quote_scalar)
      (single_quote_scalar)
    ] @property))

(block_mapping_pair
  key: (flow_node
    (plain_scalar
      (_) @property)))

(flow_mapping
  (_
    key: (flow_node
      [
        (double_quote_scalar)
        (single_quote_scalar)
      ] @property)))

(flow_mapping
  (_
    key: (flow_node
      (plain_scalar
        (_) @property))))

(escape_sequence) @string.escape

[
  (integer_scalar)
  (float_scalar)
] @number

; Days and times are plain text to the grammar.
((string_scalar) @number
  (#match? @number "^[0-9]{4}-[0-9]{2}-[0-9]{2}([Tt ][0-9:.]+ ?([Zz]|[-+][0-9:]+)?)?$"))

(boolean_scalar) @boolean

; What YAML 1.1 still takes for yes and no, as Ansible and Compose do.
((string_scalar) @boolean
  (#match? @boolean "^(yes|no|on|off|Yes|No|On|Off|YES|NO|ON|OFF)$"))

(null_scalar) @constant.builtin

(comment) @comment

(anchor "&" @label (anchor_name) @label)

(alias "*" @label (alias_name) @label)

(tag) @type

[
  (yaml_directive)
  (tag_directive)
  (reserved_directive)
] @attribute

[
  ","
  "-"
  ":"
  "?"
] @punctuation.delimiter

[
  "["
  "]"
  "{"
  "}"
] @punctuation.bracket

[
  "---"
  "..."
] @punctuation.special

[
  (double_quote_scalar)
  (single_quote_scalar)
  (block_scalar)
  (string_scalar)
] @string
