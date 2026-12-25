# Heroic fixture

A Heroic 2.22 config dir (`~/.config/heroic`) reduced to the files `heroic.rs` reads. The Epic
`installed.json` entry is a real one from the couch box with the install path and download URLs
replaced. GOG and Amazon entries, the hidden list, `timestamp.json`, a DLC and an unsafe app name are synthetic,
in the shapes Heroic writes. `images-cache/<sha256>` is a tiny JPEG named the way Heroic names
the cached box art (`sha256(art_square + "?h=400&resize=1&w=300")`).
