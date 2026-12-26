# Model that finds the sky

A small neural network that was made for this project (ADR-048). It is built into the app, and runs
only on the computer of the user (`crates/lumenark-people`).

| File | What it does |
|---|---|
| `sky.onnx` | Gets a photo as a square of 256×256 pixels, and returns how likely each of 128×128 places is sky |
| `prepare.py` | Chooses and downloads the photos for the training |
| `train.py` | Has the structure of the network, trains it, and writes `sky.onnx` with half precision |

- **License:** Apache-2.0, like the rest of the project. It does not restrict what users do with
  their photos
- **Photos:** 19,935 of the 118,287 photos of [COCO 2017](https://cocodataset.org), 7,189 of them with
  sky. These are all with the licenses "Attribution" (CC BY 2.0), "No known copyright restrictions", and
  "United States Government Work". Neither the photos nor parts of them are in the app or in the
  repository
- **Annotations:** which parts are sky, water, snow, walls, and so on comes from the panoptic annotations by the COCO Consortium,
  licensed under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)
- **Nothing else:** the training starts with random values, not with another model

## Quality

Not measured yet. The training is not finished, and `sky.onnx` is an early state of it.

## Make it again

```bash
pip install numpy pillow torch onnx
python3 assets/sky/prepare.py train 20000 annotations data
python3 assets/sky/prepare.py val 600 annotations data
python3 assets/sky/train.py data 14 assets/sky/sky.onnx
```

The heads of the scripts say where the annotations are. The training takes about two hours without a graphics
card. The values differ a little every time, so run the tests of `lumenark-people` afterwards, and
update the expected values there.
