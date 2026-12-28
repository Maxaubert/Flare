# Inter, for the chat's page

The face of the chat's page (`crates/flare/chat/`), compiled into builds with the `chat` feature as part of the page's
own text (`flare_chat::page`). Nothing is fetched. Letters that are not in it come from the system's faces.

- Source: **Inter 4.001** (`git-66647c0bb`), https://github.com/rsms/inter: the variable face as a Latin subset of 230
  characters (sha256 `3100e775e8616cd2611beecfa23a4263d7037586789b43f035236a2e6fbd4c62`).
- Licence: SIL Open Font License 1.1 (`OFL.txt`), (c) 2016 The Inter Project Authors. No Reserved Font Name.
- Modified: only the weights the page uses. With fontTools: `fonttools varLib.instancer inter.woff2 wght=400:700`, saved
  as WOFF2 again (sha256 `de6b50ed1a45f756a67e7a451beb467e4783dc1408d9265741252ffab04cc0ad`).
