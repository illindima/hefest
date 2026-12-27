; Definitions for go to definition (hefest).
(fun_decl clause: (function_clause name: (atom) @name)) @definition.function
(record_decl name: (atom) @name) @definition.class
(type_alias name: (type_name (atom) @name)) @definition.type
(pp_define lhs: (macro_lhs name: (_) @name)) @definition.macro
(module_attribute name: (atom) @name) @definition.module
