# Reference benchmark corpus

Curated classic tracker modules for differential audio testing against
libopenmpt. Each file was downloaded directly over HTTPS and verified by its
format header and SHA-256 checksum.

| File | Format | Title | Artist | Source URL | Bytes | SHA-256 |
| --- | --- | --- | --- | --- | ---: | --- |
| `mod/space_debris.mod` | MOD | Space Debris | Captain (Markus Kaarlonen) | https://api.modarchive.org/downloads.php?moduleid=57925 | 347582 | `71e1cbdc8d19fef19fdcf68021ca53e7b9e4d0cdd5266abba73dd369d70d911c` |
| `mod/stardust_memories.mod` | MOD | Stardust Memories | Jester / Sanity | https://api.modarchive.org/downloads.php?moduleid=59344 | 153676 | `65f4a9515597eafa15c09ac99d7ef4fdc0c11c57b589ba621ff7b1b45dd4ef57` |
| `mod/elysium.mod` | MOD | Elysium | Jogeir Liljedahl | https://api.modarchive.org/downloads.php?moduleid=40475 | 130010 | `73eaff8065dbc987045499b1bcf6d179a3043419a43306483caa96c93dfd4c37` |
| `s3m/second_reality.s3m` | S3M | Second Reality (Unreal II - The 2nd Reality) | Skaven (Future Crew) | https://api.modarchive.org/downloads.php?moduleid=212082 | 391312 | `02be1369df313d6c1f5c1dec8254c64a2edb7a0042bd328ff18262255f446d36` |
| `s3m/unreal.s3m` | S3M | Unreal | Purple Motion (Future Crew) | https://api.modarchive.org/downloads.php?moduleid=70783 | 245251 | `3a7cb22c3e2bf9ae38014069e2baeac1cfbf3a83a5326c960ea812affddab11e` |
| `s3m/crystal_dragon.s3m` | S3M | Crystal Dragon | Skaven (Future Crew) | https://api.modarchive.org/downloads.php?moduleid=39987 | 264338 | `daf5aa7f31e68d3858becb7dbd5bb78249ddd14f3a082fbcafe28391d57df319` |
| `xm/deadlock.xm` | XM | Dead Lock | Elwood (Jussi Salmela) | https://api.modarchive.org/downloads.php?moduleid=35280 | 505489 | `f4e6e08e4a8d34aba80d7d1f98163088aef9635fcc72203248381b6e7fa20440` |
| `xm/sick_on_monday.xm` | XM | Sick on Monday | Elwood (Jussi Salmela) | https://elwoodproductions.com/music/elw-sick.xm | 802116 | `e24b0253f243cd78d9730397423213cbcdbd7a13df277edd85600d4a95f2277a` |
| `xm/unreal_superhero.xm` | XM | Unreal Superhero | Radix | https://api.modarchive.org/downloads.php?moduleid=67561 | 28841 | `2464528df0bf9f0c35edf2ed5fb1bb02b7e9f055b9d06ec300e03da0a4b04f6c` |
| `it/winters_dream.it` | IT | Winter's Dream | Necros (Andrew Sega) | https://modland.com/pub/modules/Impulsetracker/Necros/winter%27s%20dream.it | 169816 | `490fefa4770b1c498870d529ef6b902f310138dce411ae5ab537e3b4e3e0fdc4` |
| `it/universe_electric.it` | IT | Universe Electric | Siren (Alexander Brandon) | https://modland.com/pub/modules/Impulsetracker/Siren/universe%20electric.it | 998472 | `ad4d412e84b89ee24125132db6c754b6c1214eda2ca75de74f811d46eaf0eebf` |
| `it/glass_facade.it` | IT | The Glass Facade | Basehead (Dan Gardopee) | https://modland.com/pub/modules/Impulsetracker/Basehead/the%20glass%20facade.it | 1013654 | `7fcaf2d245b01bbd228b51807505e565241a9576c12ab5a5705c9f1e53532a57` |

Format checks: MOD files end with `M.K.` at offset 1080, S3M files have
`SCRM` at offset 44, XM files start with `Extended Module: `, and IT files
start with `IMPM`.
