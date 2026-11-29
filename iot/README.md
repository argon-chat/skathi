# Skathi IoT

The parts of Skathi that only a device needs: an app as the interface of an arm64 Linux board with a touch screen, no desktop environment, and one app on screen from power-on. The plan is in the [Skathi IoT epic](https://github.com/argon-chat/skathi/issues/143).

## Licence

Everything in this directory is under the [Business Source License 1.1](LICENSE), not under the Apache-2.0 or MIT licences of the rest of the repository.

- The source is public. Development, evaluation and prototypes are free for anyone.
- Production use is free for personal and non-commercial projects, and for products whose own source is open.
- A company shipping or running a product on Skathi IoT needs a commercial licence. It is counted per product, not per device and not per developer, and nothing on the device checks it.
- Each version becomes Apache-2.0 four years after it is published.

For a commercial licence, open an issue in this repository and we will get in touch.

## For contributors

Crates here may depend on the open crates of the repository. An open crate, gpui and redjs never depend on anything here, and no IoT code goes into them: when an IoT feature needs a fix or a public interface there, that part is open.
