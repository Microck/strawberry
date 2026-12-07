# Golden Ridge clouds

The room preview includes normal and fragile cloud collision. A rider
compresses the cloud, rises with it, and launches when it springs back.
A normal cloud returns to its starting height. Fragile clouds temporarily
lose collision.

In the first Golden Ridge room, a neutral SDL replay matched the
original player's height within 0.000004 px for 180 consecutive updates
across repeated bounces. Vertical speed matched within 0.000004 px/s.
The cloud's integer collision height stayed within half a pixel of
the original cloud's fractional height.

The fragile reset has a synthetic test. Cloud artwork, sound,
wind, and a complete Golden Ridge route are not verified.
