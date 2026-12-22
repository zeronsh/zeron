// Screen-space analytical edges. Premultiplied paints and image samples
// use the same blend equations as the window. All coordinates are pixels.
struct Instance {
    @location(0) box: vec4f,
    @location(1) color: vec4f,
    @location(2) mode: vec4f,
    @location(3) uv: vec4f,
    @location(4) clip: vec4f,
    @location(5) clip2: vec4f,
    @location(6) extra: vec4f,
    @location(7) end_color: vec4f,
    @location(8) gradient: vec4f,
    @location(9) clip3: vec4f,
    @location(10) params: vec4f,
}
struct Varying {
    @builtin(position) position: vec4f,
    @location(0) @interpolate(flat) box: vec4f,
    @location(1) @interpolate(flat) color: vec4f,
    @location(2) @interpolate(flat) mode: vec4f,
    @location(3) @interpolate(flat) uv: vec4f,
    @location(4) @interpolate(flat) clip: vec4f,
    @location(5) @interpolate(flat) clip2: vec4f,
    @location(6) @interpolate(flat) extra: vec4f,
    @location(7) @interpolate(flat) end_color: vec4f,
    @location(8) @interpolate(flat) gradient: vec4f,
    @location(9) @interpolate(flat) clip3: vec4f,
    @location(10) @interpolate(flat) params: vec4f,
}
@group(0) @binding(1) var pixels: texture_2d<f32>;
@group(0) @binding(2) var linear_sampler: sampler;

@vertex fn vs(i: Instance, @builtin(vertex_index) k:u32) -> Varying {
    let corner = vec2f(f32(k & 1u),f32(k >> 1u));
    let fringe = vec2f(1.0 + 0.5*i.mode.z);
    let local = corner*(i.box.zw+2.*fringe)-fringe;
    var p=i.box.xy+local;
    if i.mode.w==2. {
        p=i.box.xy+i.gradient.xy*local.x+i.gradient.zw*local.y;
    }
    let ndc = vec4f(p*i.extra.xy+vec2f(-1.,1.),0.,1.);
    return Varying(ndc,i.box,i.color,i.mode,i.uv,i.clip,i.clip2,i.extra,i.end_color,i.gradient,i.clip3,i.params);
}
fn sd(p:vec2f, b:vec4f, radius:f32)->f32 {
    let half_size=b.zw*.5;
    let r=min(radius,min(half_size.x,half_size.y));
    let d=abs(p-b.xy-half_size)-half_size+vec2f(r);
    return min(max(d.x,d.y),0.)+length(max(d,vec2f(0.)))-r;
}
@fragment fn fs(i:Varying)->@location(0) vec4f {
    let p=i.position.xy;
    var a=saturate(.5-sd(p,i.clip,i.extra.z))*saturate(.5-sd(p,i.clip2,i.extra.w));
    if i.params.x>0. {a*=saturate(.5-sd(p,i.clip3,i.params.x));}
    if a==0. {discard;}
    var q=(p-i.box.xy)/i.box.zw;
    if i.mode.w==2. {
        let d=p-i.box.xy;
        let t=i.gradient;
        q=vec2f(t.w*d.x-t.z*d.y,t.x*d.y-t.y*d.x)/(t.x*t.w-t.y*t.z)/i.box.zw;
    }
    var dist=sd(p,i.box,i.mode.y);
    if i.mode.x==1. {
        let h=i.box.zw*.5;
        let v=(q-.5)*2.;
        dist=(length(v)-1.)*length(v)/max(length(v/h),1e-6);
        if dot(v,v)<1e-8 {dist=-min(h.x,h.y);}
    }
    if i.mode.x==4. {
        let d=abs(p-i.box.xy-i.box.zw*.5)-i.box.zw*.5;
        dist=max(d.x,d.y);
    }
    if i.mode.z>0. {dist=abs(dist)-i.mode.z*.5;}
    var paint=i.color;
    if i.mode.x==2. || i.mode.x==3. {
        let uv0=i.uv.xy+q*i.uv.zw;
        var sample=textureSampleLevel(pixels,linear_sampler,uv0,0.);
        if i.mode.x==3. {
            // Padded glyph/icon atlas. Its own coverage includes the fringe.
            // Integrate a screen pixel over the glyph. At overview sizes
            // the centre can be outside the mask while its stem is visible.
            let step=i.uv.zw/i.box.zw;
            let footprint=max(step.x,step.y)*f32(textureDimensions(pixels).x);
            let half_texel=.5/vec2f(textureDimensions(pixels));
            let lo=i.uv.xy-half_texel;
            let hi=i.uv.xy+i.uv.zw+half_texel;
            if footprint>2.4 {
                sample=vec4f(0.);
                for(var y=-1;y<=1;y++){
                    for(var x=-1;x<=1;x++){
                        let uv=uv0+vec2f(f32(x),f32(y))*step/3.;
                        sample+=textureSampleLevel(pixels,linear_sampler,clamp(uv,lo,hi),0.);
                    }
                }
                sample/=9.;
            } else if footprint>1.25 {
                let tap=step*.25;
                let flip=vec2f(tap.x,-tap.y);
                sample=.25*(textureSampleLevel(pixels,linear_sampler,clamp(uv0+tap,lo,hi),0.)+
                            textureSampleLevel(pixels,linear_sampler,clamp(uv0-tap,lo,hi),0.)+
                            textureSampleLevel(pixels,linear_sampler,clamp(uv0+flip,lo,hi),0.)+
                            textureSampleLevel(pixels,linear_sampler,clamp(uv0-flip,lo,hi),0.));
            } else if any(uv0<lo) || any(uv0>hi) {discard;}
            return sample*paint*a;
        }
        let uv=i.uv.xy+q*i.uv.zw;
        if any(uv<vec2f(0.)) || any(uv>vec2f(1.)) {discard;}
        paint*=sample;
    }
    if i.mode.w==1. {
        let v=i.gradient.zw-i.gradient.xy;
        paint=mix(i.color,i.end_color,saturate(dot(p-i.gradient.xy,v)/max(dot(v,v),1e-12)));
    }
    return paint*a*saturate(.5-dist);
}
