/** Native fragment materials use the same periodic noise lattice and palette as the CPU painters. */
import { SUN_X, SUN_Y } from './lighting/geometry';

export const pixelNoise = `
uniform highp sampler2D lattice;
vec3 noiseGrad(vec2 p) {
  ivec2 i = ivec2(floor(p));
  vec2 f = fract(p), u = f*f*f*(f*(f*6.-15.)+10.), du = 30.*f*f*(f-1.)*(f-1.);
  float a = texelFetch(lattice, i & 255, 0).r;
  float b = texelFetch(lattice, (i+ivec2(1,0)) & 255, 0).r;
  float c = texelFetch(lattice, (i+ivec2(0,1)) & 255, 0).r;
  float d = texelFetch(lattice, (i+ivec2(1,1)) & 255, 0).r;
  float k = a-b-c+d;
  return vec3(mix(mix(a,b,u.x),mix(c,d,u.x),u.y), (b-a+k*u.y)*du.x, (c-a+k*u.x)*du.y);
}
float noiseAt(vec2 p) {
  vec2 f=fract(p), u=f*f*f*(f*(f*6.-15.)+10.);
  return texture(lattice,(floor(p)+u+.5)/256.).r;
}
vec2 octave(vec2 p) { return mat2(.8,.6,-.6,.8)*p*2.03+vec2(17.3,-9.7); }
float fbm(vec2 p) { return (2.*noiseAt(p)+noiseAt(octave(p)))/3.; }
vec3 fbm3Grad(vec2 p) {
  mat2 rot = mat2(.28,.96,-.96,.28);
  vec3 a = noiseGrad(p), b = noiseGrad(octave(p)), c = noiseGrad(rot*p*4.12+vec2(-23.1,31.4));
  float h = (4.*a.x+2.*b.x+c.x)/7.;
  vec2 grad = (4.*a.yz + 4.06*mat2(.8,-.6,.6,.8)*b.yz + 4.12*transpose(rot)*c.yz)/7.;
  return vec3(h,grad);
}
`;

export const terrainMaterial = `
vec3 meadow(vec2 w) {
  vec3 topo = fbm3Grad(w*.052+vec2(4.3,-7.1));
  float h = topo.x;
  float lit = clamp(-dot(topo.yz,vec2(${SUN_X},${SUN_Y}))*2.35,-1.,1.);
  float bio = noiseAt(w*.088+vec2(-11.4+(h-.5)*.65,6.2));
  float u = clamp(bio*.66+h*.42-.06,0.,1.)*2.;
  vec3 grass = mix(vec3(78,122,61),vec3(105,148,73),min(u,1.)) + max(u-1.,0.)*vec3(31,21,10);
  float turf = (noiseAt(w*.84+vec2(1.9,-3.4))-.5)*9.5 + (noiseAt(w*2.9+vec2(-5.1,2.8))-.5)*7.2;
  return grass + lit*(lit>=0. ? vec3(16.5,15,2.5) : vec3(13.5,8.5,1)) + turf*vec3(.9,1,.65);
}
vec3 ocean(vec2 w, float depth, float lit) {
  float body = noiseAt(mat2(.048,-.016,.021,.054)*w);
  float swell = noiseAt(mat2(.10,-.13,.06,.19)*w + body*vec2(1.8,1.));
  float light = smoothstep(.39,.65,swell)*(.35+body*.65);
  vec3 water = vec3(30,76,107) + body*vec3(7,12,13) + light*vec3(3,7,7);
  if (depth >= 5.) return water;
  float bank = noiseAt(w*vec2(.14,.13)+vec2(7.1,-3.6));
  float exposure = smoothstep(-.45,.65,lit);
  float shelter = (1.-exposure)*smoothstep(.28,.8,bank), reach = .55+shelter*3.5;
  water += (vec3(9,14,8)+shelter*vec3(10,11,5))*(1.-smoothstep(reach*.58,reach,depth));
  water += (vec3(12,13,7)+shelter*vec3(10,9,0))*(1.-smoothstep(reach*.11,reach*.36,depth));
  if (depth >= .4) return water;
  float chop = noiseAt(w*vec2(.76,.58)+vec2(2.8,-1.4));
  float crest = .055+bank*.14+chop*.05;
  float foam = exposure*smoothstep(.35,.76,chop)*(1.-smoothstep(.012,.09,abs(depth-crest)));
  return mix(water,vec3(206,220,208),foam);
}
vec3 shore(vec2 w, float h, float lit) {
  float beach = noiseAt(w*.11+vec2(5.1,-6.3)), edge = mix(.24,.78,beach);
  float micro = (noiseAt(w*2.4+vec2(2.3,-1.4))-.5)*13.;
  vec3 dry = mix(vec3(220,205,160),vec3(164,158,136),(1.-smoothstep(.18,.48,beach))*.62);
  vec3 sand = mix(vec3(158,144,110),dry,smoothstep(0.,.16,h)) + micro*vec3(.92,.86,.68)+lit*vec3(12,10,5);
  if (h <= edge*.78) return sand;
  float bluff = smoothstep(edge*.78,edge+.52,h+micro*.02);
  float grass = smoothstep(edge+.30,2.05,h+micro*.013);
  vec3 rim = mix(sand,vec3(142,164,88),bluff) + bluff*(1.-grass)*lit*16.*vec3(1,.9,.35);
  return mix(rim,meadow(w),grass);
}
vec3 ground(vec2 w, vec2 pixel, float scale, int kind) {
  if (kind == 1) return meadow(w);
  if (kind == 2) return ocean(w,5.,0.);
  vec2 cell = kind==4 ? (w-fieldOrigin.xy)/fieldOrigin.z : pixel/8.+1.;
  if (kind==4 && (any(lessThan(cell,vec2(0))) || any(greaterThanEqual(cell,vec2(textureSize(field,0)-1))))) return ocean(w,5.,0.);
  ivec2 i = ivec2(floor(cell));
  vec2 t = fract(cell);
  float a=texelFetch(field,i,0).r, b=texelFetch(field,i+ivec2(1,0),0).r;
  float c=texelFetch(field,i+ivec2(0,1),0).r, d=texelFetch(field,i+1,0).r;
  float top=mix(a,b,t.x), bottom=mix(c,d,t.x);
  float base = mix(top,bottom,t.y);
  if (base < -5.16) return ocean(w,5.,0.);
  if (base > 2.36) return meadow(w);
  float h = base + (noiseAt(w*.85+vec2(2.7,-4.3))-.5)*.32;
  if (h >= 2.2) return meadow(w);
  vec2 gradient = vec2(mix(b-a,d-c,t.y),bottom-top);
  if (kind==4) gradient = vec2((gradient.x-gradient.y)/64.,(gradient.x+gradient.y)/32.)*8./(fieldOrigin.z*scale);
  float lit=clamp(dot(vec2(-.78,.62),gradient)*max(.4,scale*1.8),-1.,1.);
  return h < 0. ? ocean(w,-h,lit) : shore(w,h,lit);
}
`;
