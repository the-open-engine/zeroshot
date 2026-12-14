/** The town material evaluates its outline, edge feather, and surface grain at each display pixel. */
export const townMaterial = `
uniform vec2 townGrade;
uniform int outlineCount;
float radiusAt(vec2 delta, int row, int count) {
  float angle = dot(delta,delta)<1e-8 ? 0. : atan(delta.y,delta.x);
  float index = fract(angle/6.28318530718+1.)*float(count);
  int i = int(floor(index));
  return mix(texelFetch(field,ivec2(4+i,row),0).r,texelFetch(field,ivec2(4+(i+1)%count,row),0).r,fract(index));
}
vec4 interior(vec2 w, float frac, float d, float m, float civ, float ruin) {
  float feather = 1.-smoothstep(-2.15,.15,d);
  float micro = (noiseAt(w*1.65+vec2(5.1,-3.9))-.5)*.7+(noiseAt(w*4.1+vec2(-2.7,1.8))-.5)*.3;
  vec3 grass = mix(vec3(156,188,92),vec3(182,206,106),m);
  vec4 color=vec4(mix(grass,vec3(128,146,122),min(1.,ruin*1.12))+micro*9.,(22.+clamp((civ-.04)/.36,0.,1.)*68.)*feather);
  if (color.a<5.5) color=vec4(164,192,98,0);
  float f=frac+(m-.5)*.22;
  if (civ>=.26) {
    float edge=.56+clamp((civ-.26)/.44,0.,1.)*.28;
    vec3 earth=mix(vec3(164,154,106),vec3(192,174,126),m);
    vec4 layer=vec4(mix(earth,vec3(120,140,112),min(1.,ruin*1.08))+micro*13.,(94.+clamp((civ-.26)/.42,0.,1.)*68.)*feather);
    color=mix(color,layer,1.-smoothstep(edge-.14,edge+.16,f));
  }
  if (civ>=.56) {
    float edge=.54+clamp((civ-.56)/.36,0.,1.)*.24;
    float blend=1.-smoothstep(edge-.14,edge+.14,f);
    if (blend>.01) {
      float tone=mix(m,fbm(w*.58+vec2(4.1,-3.3)),.52);
      float wear=(noiseAt(w*1.45+vec2(-2.4,5.1))-.5)*11.;
      float gravel=(noiseAt(w*3.8+vec2(2.1,-1.7))-.5)*7.5+micro*8.5;
      vec3 stone=mix(vec3(176,170,147),vec3(198,191,166),tone)+(wear+gravel)*vec3(1,.92,.74);
      vec3 ruined=vec3(138,147,141)+wear*vec3(.65,.62,.60)+gravel*vec3(.60,.60,.55);
      stone=mix(stone,ruined,min(1.,ruin*1.12));
      if (ruin>=.3) stone=mix(stone,vec3(92,128,78),.72*smoothstep(.58-ruin*.22,.76-ruin*.18,fbm(w*.44+vec2(-2.1,4.3))));
      color=mix(color,vec4(stone,(144.+clamp((civ-.56)/.34,0.,1.)*52.)*feather),blend);
    }
  }
  return color.a<4.5 ? vec4(0) : color/255.;
}
vec4 town(vec2 w) {
  vec2 center=vec2(texelFetch(field,ivec2(0,0),0).r,texelFetch(field,ivec2(1,0),0).r);
  float dist=length(w-center);
  if (dist>texelFetch(field,ivec2(2,0),0).r+5.) return vec4(0);
  float radius=radiusAt(w-center,0,int(texelFetch(field,ivec2(3,0),0).r));
  float macro=fbm(w*.24+vec2(3.1,-1.7));
  float d=dist-radius+(macro-.5)*1.85+(noiseAt(w*.68+vec2(-2.3,4.2))-.5)*.55;
  float civ=townGrade.x, reach=1.4+clamp((civ-.12)/.52,0.,1.)*3.1;
  if (d<.15) return interior(w,dist/max(.01,radius),d,macro,civ,townGrade.y);
  if (civ<.12 || d>reach) return vec4(0);
  for (int i=1;i<outlineCount;i++) {
    vec2 delta=w-vec2(texelFetch(field,ivec2(0,i),0).r,texelFetch(field,ivec2(1,i),0).r);
    if (length(delta)<radiusAt(delta,i,int(texelFetch(field,ivec2(3,i),0).r))*1.02) return vec4(0);
  }
  float grove=smoothstep(.35,.76,fbm(w*.21+vec2(3.4,-4.1)));
  float ring=smoothstep(.08,1.05,d)*(1.-smoothstep(reach*.42,reach,d));
  float dapple=.58+noiseAt(w*1.45+vec2(-1.4,6.2))*.28+noiseAt(w*3.4+vec2(2.7,-4.1))*.14;
  float alpha=ring*grove*dapple*(34.+clamp((civ-.12)/.42,0.,1.)*32.);
  return alpha<3.5 ? vec4(0) : vec4(36,70,32,alpha)/255.;
}
`;
