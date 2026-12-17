/** Orbital's sandstone, ridges and wind-blown grit. Matches the tile painter in skins/orbital-terrain.ts. */
import { SUN_X, SUN_Y } from './lighting/geometry';

export const canyonMaterial = `
vec3 canyon(vec2 w, float scale) {
  vec3 topo = fbm3Grad(w*.058+vec2(-3.2,5.7));
  float h = topo.x;
  // Convert the analytic slope to the CPU painter's eight-pixel, isometric sampling grid.
  vec2 slope = vec2(topo.y-topo.z,2.*(topo.y+topo.z))*(.058/8.);
  float macroLit = dot(slope,vec2(-.78,.62))*max(2.5/scale,8.5);

  mat2 rot = mat2(.8,.6,-.6,.8);
  vec3 ridge = noiseGrad(rot*w*.095+(h-.5)*vec2(1.9,-1.6)+vec2(14.3,-8.9));
  float crest = 1.-abs(ridge.x-.5)*2.;
  vec2 grad = transpose(rot)*ridge.yz*.095;
  float ridgeLit = -dot(grad,vec2(${SUN_X},${SUN_Y}))*(ridge.x>=.5 ? -2. : 2.)*crest*7.5;
  float edge = cos(h*20.5);
  float lit = clamp(macroLit*(1.+edge*.42)+ridgeLit,-1.,1.);
  float terraced = clamp(h*.78+crest*crest*.22+sin(h*20.5)*.018,0.,1.);

  vec2 wind = mat2(.86,.51,-.51,.86)*w;
  float dune = noiseAt(wind*vec2(.14,.48)+vec2(2.1,-4.4));
  float grit = (noiseAt(w*2.4+vec2(3.1,-2.4))-.5)*11.+(noiseAt(w*5.8+vec2(-1.7,4.3))-.5)*6.;
  float u = mix(terraced,dune,.24)*2.;
  vec3 rock = mix(vec3(55,39,34),vec3(81,57,43),min(u,1.))+max(u-1.,0.)*vec3(29,20,12);
  float rim = max(0.,lit)*max(0.,edge)*6.5;
  rock += lit*(lit>=0. ? vec3(18,12.5,6.5) : vec3(13,9.5,5.5));
  return rock + rim*vec3(1,.72,.45) + grit*vec3(1,.78,.62);
}
`;
