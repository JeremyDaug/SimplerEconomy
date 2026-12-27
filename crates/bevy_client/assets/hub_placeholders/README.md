# Home Hex placeholder art

Temporary 2D Editorial / Cartographic Print art for the Home Hex: ligne claire
ink linework, warm matte paper washes, and light architectural hatching.
Every file is a PNG with a transparent background.

The board is assembled in `crates/bevy_client/src/scene.rs` from these plates.
To replace a piece, overwrite the PNG with the same file name and the same
pixel size. No code change is needed. If the pixel size changes, the plate
still loads, but anchors given in pixels (windmill hub, chimney tops, ship
lanes) are relative to the sizes listed below, so keep those landmarks in
the same relative spot or update the pixel constants in `scene.rs`.

| File | Pixels | Placement | World footprint |
| --- | --- | --- | --- |
| `hex_board_base.png` | 1024 x 1024 | Flat on the ground, image top = north | Square from world x -18 to 18 and z -19 to 17 (36 x 36 units). Core hex radius 10 is centered at (0, 0). |
| `sector_market_plaza.png` | 512 x 512 | Billboard facing the Home Hex camera | 5.6 wide, bottom center on the ground at (0, 2.3) |
| `sector_government.png` | 512 x 512 | Billboard | 6.6 wide, bottom center at (0, -3.6) |
| `sector_firms.png` | 512 x 512 | Billboard | 6.4 wide, bottom center at (-5.4, 2.9). Chimney tops near pixels (118, 128) and (392, 138) |
| `sector_pops.png` | 512 x 512 | Billboard | 6.4 wide, bottom center at (5.4, 2.9) |
| `sector_player.png` | 512 x 512 | Billboard | 6.4 wide, bottom center at (0, 8.0) |
| `sector_harbor.png` | 768 x 320 | Billboard | 12.0 wide, bottom center at (0, -9.9). Ship lanes near pixel rows 225 and 285 |
| `sector_extraction.png` | 512 x 512 | Billboard | 7.2 wide, bottom center at (-12.6, 4.4) |
| `sector_agriculture.png` | 512 x 512 | Billboard | 7.4 wide, bottom center at (12.6, 4.6). Windmill hub at pixel (112, 118); the tower is drawn without sails |
| `anim_windmill_sails.png` | 256 x 256 | Billboard, rotates around its center | About 2.7 square, centered on the windmill hub |
| `anim_harbor_vessel.png` | 256 x 160 | Billboard, drifts and bobs, mirrored to face travel | 2.3 wide |
| `anim_smoke_puff.png` | 128 x 128 | Billboard, rises and fades above the chimneys | About 0.35 to 1.1 wide |

"Billboard" means the plate stands parallel to the tilted Home Hex camera, so
front-elevation drawings keep their drawn proportions. The bottom center of
each sector plate is where the middle of its bottom edge meets the ground.

Sector picking still uses the ground plane, so the drawings can be replaced
without changing hit areas.

The base plate uses alpha masking so it writes depth and stays behind the
sector plates. Keep its background fully transparent and its painted areas
mostly opaque.
