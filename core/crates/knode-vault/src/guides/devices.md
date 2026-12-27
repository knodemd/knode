# Putting a person's notes on their phone or another computer

You are an agent helping a person have their Knode on another device. The person approves every
device: you prepare everything and tell them what to touch.

1. `knode setup --json`, item `devices`, says whether this computer is ready and, if not, what is
   missing. Usually it is [Tailscale](https://tailscale.com/download): the person installs it and signs
   in **on both devices with the same account of their own**, not the network of their work. If it says
   that the network gives no certificates, they turn on HTTPS Certificates in Tailscale's admin page,
   under DNS. A network run with Headscale cannot give them.
2. Agree on which spaces go to the device. Suggest the ones they use every day, and leave private ones
   out unless they ask.
3. Tell them to open Knode here, **Settings > Devices > Connect a device**, choose the spaces, and scan the
   code with Knode on the phone. You cannot show the code yourself, and must not ask for it: whoever has
   it can ask to come in. In a terminal of their own, `knode devices connect` does the same.
4. Both show a number. **Only the person compares it and says yes.** If it is not the same, they say no.
5. The first time, Knode shows a recovery phrase of 24 words. They keep it in their password manager or on
   paper. Never ask to see it, and never save it in a note.
6. Check with `knode devices`: the new one is in the list. Ask them to write a note here and look for it
   there.

Tell them what to expect: with both in the same Tailscale network and this computer awake, changes take
seconds. Without that, each device keeps working with its own copy and catches up later.
`knode devices remove <device>` takes one out; what it already has stays on it.
