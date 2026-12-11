(identifier) @variable
(comment) @comment
(literal) @string
((literal) @number
  (#match? @number "^[-+]?[0-9]+(\\.[0-9]+)?$"))
(keyword_null) @constant.builtin
[(keyword_true) (keyword_false)] @boolean

[
  (keyword_select)
  (keyword_from)
  (keyword_where)
  (keyword_join)
  (keyword_insert)
  (keyword_into)
  (keyword_values)
  (keyword_update)
  (keyword_delete)
  (keyword_create)
  (keyword_show)
  (keyword_case)
  (keyword_when)
  (keyword_then)
  (keyword_else)
  (keyword_order)
  (keyword_group)
  (keyword_limit)
  (keyword_as)
] @keyword
