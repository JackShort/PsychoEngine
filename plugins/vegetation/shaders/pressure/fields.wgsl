    bend_bounds:array<vec4f,128>, // first base xyz, track radius squared (negative for sweep)
    bend_info:array<vec4f,128>, // stir radius squared, pose count, peak motion, reserved
    bend_releases:array<vec4f,1152>, // three releases per slot, three vectors per release
