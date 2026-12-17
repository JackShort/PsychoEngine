//! Isolated metered probe of the shipping Ocean code. Clock and forcing change
//! independently so that the effect of a single variable can be measured.
#![no_std]
mod psy;
mod waves;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}

#[unsafe(no_mangle)]
pub extern "C" fn step(_: u32) -> i32 {
    let tick = psy::frame().tick;
    let mut header = [[0.; 4]; 46];
    header[0] = [0.3, 0.75, 13., 120000.];
    header[1] = [-0.96, 0.28, -6., 0.4];
    header[2] = [-1., 0.24, 1.24, 30.];
    header[3] = [-0.75, -0.9, 0.48, 15.];
    header[4][0] = 11.;
    match tick {
        1 | 2 => (),
        3 => header[4][0] = 914732.,
        4..=6 => {
            header[0][2] = 0.;
            if tick == 4 {
                header[3][2] = 0.
            }
            if tick == 5 {
                header[2][2] = 0.
            }
        }
        7..=11 => {
            header[2][2] = 0.;
            header[3][2] = 0.;
            match tick {
                8 => {
                    header[1][0] = -0.28;
                    header[1][1] = -0.96;
                }
                9 => header[0][3] = 12000.,
                10 => header[0][2] = 7.,
                11 => header[0][2] = 0.,
                _ => (),
            }
        }
        12 => header[0][1] -= 0.001,
        13 => header[0][1] += 0.001,
        14 => {
            // Two waves occupying the same pair, with opposite velocity.
            header[0][2] = 0.;
            header[3] = [1., -0.24, 0.48, 30.];
        }
        _ => header[0][1] = tick as f32 / 60.,
    }
    let modes = waves::prepare(&header);
    let mut data = [[0.; 10]; 12];
    for (i, row) in data.iter_mut().enumerate() {
        let x = [
            0., 1.5, -3., 6., -7.4, 0.27, 6.2, 31.7, -57.8, 191.99, -0.01, 192.27,
        ][i];
        let z = [
            0., -3., -6., 9., -0.5, 9.8, 1.4, 11.04, 45.28, 2.3, 2.3, 9.8,
        ][i];
        let (h, n, v) = waves::sample(&modes, x, z);
        *row = [
            x,
            z,
            h - header[0][0],
            v[1],
            -n[0] / n[1],
            -n[2] / n[1],
            v[0],
            v[2],
            header[0][1],
            tick as f32,
        ];
    }
    waves::publish(&modes);
    psy::publish(psy::key("probe"), &data);
    0
}
