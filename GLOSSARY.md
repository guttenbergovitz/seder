# Seder glossary

## Collection type

A top-level content type declared under the `collections` key in
`contenttypes.yaml`. It defines a set of fields shared by many records.

## Collection field

A field with `type: collection`. Its value is an ordered list of entries, each
entry containing values for the field's declared sub-fields. It lets editors
add and reorder repeatable groups such as page sections.

## Set field

A field with `type: set`. Its value is one object containing a fixed group of
declared sub-fields. Unlike a collection field, it does not repeat.

## Block field

A record field with `type: block`. It holds an ordered list of entries.
Each entry identifies its variant and stores values for that variant's
declared fields.

## Slug

A short identifier made up of lowercase ASCII letters and digits separated
by hyphens. A slug can be set by an editor or generated from a declared source
field, such as a title. The slug field does not confer uniqueness or create a
public URL.
