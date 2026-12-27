; Definitions for go to definition (hefest).
(function_definition (signature (call_expression . (identifier) @name))) @definition.function
(macro_definition (signature (call_expression . (identifier) @name))) @definition.macro
(struct_definition (type_head (identifier) @name)) @definition.class
(struct_definition (type_head (binary_expression . (identifier) @name))) @definition.class
(abstract_definition (type_head (identifier) @name)) @definition.class
(abstract_definition (type_head (binary_expression . (identifier) @name))) @definition.class
(module_definition name: (identifier) @name) @definition.module
(assignment . (call_expression . (identifier) @name)) @definition.function
(const_statement (assignment . (identifier) @name)) @definition.constant
