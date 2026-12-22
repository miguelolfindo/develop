# Develop camera profiles

The colour behind the **Develop** profile. These text files are built into the program.

- **Measured profiles** for 17 cameras: Canon EOS 100D, 200D, 1D X Mark II, 5D, 5D Mark II, 5D Mark III,
  5D Mark IV, 5DS, M and R5; Hasselblad L1D-20c; Nikon D810 and D850; Sony a6400, a7 III, a7R III and a9.
- **Sony a7R V** (`Sony_ILCE-7RM5.txt`) uses the a7R III's numbers until it has been measured itself.
- **Every other camera** uses `_generic.txt`, a general correction on top of the raw decoder's colour.

Each file holds numbers for daylight and for warm light, which Develop blends by the Temperature slider, a
tone curve (which ends at `curve_white`, the brightness that becomes white) and the strength of the shadow
fade.

## Source and license

Derived from camera measurements by Weta Digital, Physlight (Winquist and Thurston, 2022), Apache License 2.0,
<https://doi.org/10.5281/zenodo.6590768>. The measurements were converted into colour profiles. The license text
is in `LICENSE-Physlight.txt`.
