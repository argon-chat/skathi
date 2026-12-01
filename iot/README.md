# Skathi IoT

The parts of Skathi that only a device needs: an app as the interface of an arm64 Linux board with a touch screen, no desktop environment, and one app on screen from power-on. The plan is in the [Skathi IoT epic](https://github.com/argon-chat/skathi/issues/143).

## Licence

Everything in this directory is under the [Business Source License 1.1](LICENSE), not under the Apache-2.0 or MIT licences of the rest of the repository.

- The source is public. Development, evaluation and prototypes are free for anyone.
- Free in production: personal use; non-commercial use by individuals and by charitable, educational and public research organisations; products whose complete source is public under an OSI-approved licence.
- Business: $499 per year per product line, for commercial shipping and internal production use. Any number of devices with no per-device royalties, the whole team, SDK updates included. It is counted per product line, not per device or per developer, and nothing on the device checks it.
- Enterprise and OEM: by contract.
- Each version becomes Apache-2.0 four years after it is published.

For a Business licence or Enterprise and OEM terms, write to [sales@skathi.land](mailto:sales@skathi.land).

## For contributors

Crates here may depend on the open crates of the repository. An open crate, gpui and redjs never depend on anything here, and no IoT code goes into them: when an IoT feature needs a fix or a public interface there, that part is open.
