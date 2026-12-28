# External source example

Copies the starships of the public [swapi.dev](https://swapi.dev) API into a `starships`
collection, for articles to refer to. It is opt-in: nothing in the default configuration contacts
a third party.

```sh
export SCHEMA_PATH=examples/external-source/contenttypes.yaml DATABASE_URL=./data/starships.db
seder source preview swapi-starships   # stores nothing
seder source sync swapi-starships
ADMIN_PASSWORD=choose-one seder
```

`swapi.dev` is run by volunteers and may be slow or away. A run that fails changes nothing.

The handbook page "External sources" explains the keys, authentication and what happens when an
item disappears.
