; The languages inside a Vue single-file component. Hefest's own conventions:
; @injection.content is the embedded code; the language is the text of
; @injection.language, or the `injection.language` property; a match with an explicit
; language wins over a default for the same code.

; <script lang="ts">, <script lang="tsx">, …
(script_element
  (start_tag
    (attribute
      (attribute_name) @_attr
      (quoted_attribute_value (attribute_value) @injection.language)))
  (raw_text) @injection.content
  (#eq? @_attr "lang"))

; <script> without lang: JavaScript
((script_element (raw_text) @injection.content)
  (#set! injection.language "javascript"))

; <style lang="scss">, …: highlighted as CSS
((style_element (raw_text) @injection.content)
  (#set! injection.language "css"))
